// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-server`: the TFS file service. Owns one TFS pool and serves it over the endpoint `tfs`
//! (protocol in `../tfs-protocol.rs`). The kernel starts it at boot and keeps the only send
//! capability; the shell's file commands reach it through `tfs-client`. A second endpoint,
//! `tfs-settings`, serves `settings-server` and reaches only the settings directories
//! ([`access`], ADR-0028).
//!
//! Where the pool lives: with a `block` capability (a disk driver's block service,
//! `../block-protocol.rs`) the pool on that disk is mounted, or a blank or scratch disk is
//! formatted ([`service::classify`]) if the driver marks it as a virtual test disk
//! (`FLAG_AUTO_FORMAT`, virtio-blk only); any other disk is left alone. Without a disk, or when
//! the disk cannot be used, the pool is in RAM, and the console says so.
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

#[cfg(any(test, target_os = "none"))]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;

#[cfg_attr(not(target_os = "none"), allow(dead_code))] // only the host tests use it there
mod access;
#[cfg(target_os = "none")]
mod block;
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // only the host tests use it there
mod service;

#[cfg(target_os = "none")]
mod heap;

#[cfg(all(test, not(target_os = "none")))]
mod peak;

#[cfg(target_os = "none")]
mod target {
    use crate::access::{self, Access};
    use crate::block::BlockClient;
    use crate::protocol::{self, ERR_MALFORMED, FAILURE};
    use crate::service::{DiskKind, POOL_BLOCKS, Service, classify};
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicU32, Ordering};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, clock_get, debug_write, exit,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE},
    };
    use tfs::dev::{BlockDevice, IoError, MemDevice};

    libtoren::entry!(run);

    /// The serving threads' stacks. TFS keeps block buffers on the stack; the startup stack
    /// (16 KiB, docs/ABI.md) is too small for it. One unmapped guard page lies below each.
    /// The second serves `tfs-settings` and exists only when the kernel gives that endpoint.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 256 * 1024;
    const SETTINGS_STACK_BASE: u64 = STACK_BASE + STACK_SIZE + 0x1000;

    /// Handles set by `run` before the serving threads exist: `tfs`, `block` and
    /// `tfs-settings` (0: none), and the lock (a notification, see [`with_service`]).
    static TFS: AtomicU32 = AtomicU32::new(0);
    static BLOCK: AtomicU32 = AtomicU32::new(0);
    static SETTINGS: AtomicU32 = AtomicU32::new(0);
    static LOCK: AtomicU32 = AtomicU32::new(0);

    /// The pool, shared by the serving threads. Set once by the `tfs` thread, before it
    /// first releases [`LOCK`]; used only while holding it.
    struct Shared(UnsafeCell<Option<Service<Device>>>);
    // SAFETY: every access holds the lock (`with_service`), which only one thread can hold.
    unsafe impl Sync for Shared {}
    static SERVICE: Shared = Shared(UnsafeCell::new(None));

    /// The lock bit in [`LOCK`]: set while the lock is free.
    const FREE: u64 = 1;

    /// Run `f` on the pool while holding the lock. The lock is a notification used as a
    /// binary semaphore: `wait` takes the bit atomically (so one waiter wins and the others
    /// sleep), `signal` puts it back. The threads sleep in `recv`, not here, so the kernel's
    /// readiness and shutdown checks (`has_receiver`, `closed_and_idle`) see them as they
    /// saw the single thread before.
    fn with_service<R>(f: impl FnOnce(&mut Service<Device>) -> R) -> Result<R, Error> {
        let lock = Notification(Handle::from_raw(LOCK.load(Ordering::Acquire))?);
        lock.wait(Deadline::Never)?;
        // SAFETY: this thread holds the lock (see `Shared`).
        let result = unsafe { (*SERVICE.0.get()).as_mut() }.map(f);
        lock.signal(FREE)?;
        result.ok_or(Error::NoMemory)
    }

    fn run(start: Startup<'_>) -> u32 {
        let Some(endpoint) = start.capability("tfs") else {
            let _ = debug_write("tfs-server: FAIL missing endpoint\n");
            return 1;
        };
        TFS.store(endpoint.raw(), Ordering::Release);
        BLOCK.store(
            start.capability("block").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        // Only when the kernel gives it (ADR-0028, `settings-server`).
        SETTINGS.store(
            start.capability("tfs-settings").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        if crate::heap::init().is_err() {
            let _ = debug_write("tfs-server: FAIL no memory for the heap\n");
            return 1;
        }
        // Created taken: the `tfs` thread releases it once the pool is open. Kept for the
        // process's life.
        let Ok(lock) = Notification::create() else {
            let _ = debug_write("tfs-server: FAIL no lock\n");
            return 1;
        };
        LOCK.store(lock.handle().raw(), Ordering::Release);
        core::mem::forget(lock);
        // SAFETY: the range is reserved for this stack and owned by the new thread only.
        if unsafe { start_thread(STACK_BASE, serve_start as *const () as u64) }.is_err() {
            let _ = debug_write("tfs-server: FAIL no serving thread\n");
            return 1;
        }
        // The serving threads keep the process alive.
        libtoren::thread_exit()
    }

    /// Map a stack at `base` and start a thread at `entry` on it.
    ///
    /// # Safety
    /// `base..base + STACK_SIZE` must be reserved for this thread's stack.
    unsafe fn start_thread(base: u64, entry: u64) -> Result<u64, Error> {
        // SAFETY: see the function's contract.
        unsafe {
            libtoren::mem_map(base, STACK_SIZE, crate::heap::MAP_WRITE)
                .and_then(|_| libtoren::thread_create(entry, base + STACK_SIZE, 0))
        }
    }

    // Entered on a 16-aligned stack with no return address: align for the System V call.
    core::arch::global_asm!(
        ".global tfs_serve_start",
        "tfs_serve_start:",
        "and rsp, -16",
        "call {main}",
        "ud2",
        ".global tfs_settings_start",
        "tfs_settings_start:",
        "and rsp, -16",
        "call {settings}",
        "ud2",
        main = sym serve_main,
        settings = sym settings_main,
    );
    unsafe extern "C" {
        #[link_name = "tfs_serve_start"]
        fn serve_start();
        #[link_name = "tfs_settings_start"]
        fn settings_start();
    }

    /// The `tfs` thread: open the pool, start the `tfs-settings` thread if there is that
    /// endpoint, then serve ordinary clients.
    extern "C" fn serve_main(_: u64) -> ! {
        let block = Handle::from_raw(BLOCK.load(Ordering::Acquire)).ok();
        let served = Handle::from_raw(TFS.load(Ordering::Acquire)).and_then(|endpoint| {
            let Some(service) = open_pool(block) else {
                let _ = debug_write("tfs-server: FAIL could not create the RAM pool\n");
                return Err(Error::NoMemory);
            };
            // SAFETY: the lock was created taken and nobody has released it yet, so this
            // thread holds it.
            unsafe { *SERVICE.0.get() = Some(service) };
            let lock = Notification(Handle::from_raw(LOCK.load(Ordering::Acquire))?);
            lock.signal(FREE)?;
            if Handle::from_raw(SETTINGS.load(Ordering::Acquire)).is_ok() {
                // SAFETY: the range is reserved for this stack and owned by the new thread.
                let started = unsafe {
                    start_thread(SETTINGS_STACK_BASE, settings_start as *const () as u64)
                };
                if started.is_err() {
                    // Settings fall back to their defaults; files keep working.
                    let _ = debug_write("tfs-server: WARNING no thread for settings\n");
                }
            }
            serve(Endpoint(endpoint), Access::General, block)
        });
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL\n");
        }
        exit(u32::from(served.is_err()))
    }

    /// The `tfs-settings` thread: serve `settings-server`, only in the settings directories.
    extern "C" fn settings_main(_: u64) -> ! {
        let served = Handle::from_raw(SETTINGS.load(Ordering::Acquire))
            .and_then(|endpoint| serve(Endpoint(endpoint), Access::Settings, None));
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL settings endpoint\n");
        }
        // Ordinary clients keep their service.
        libtoren::thread_exit()
    }

    /// The pool's device: one type for both, so TFS is compiled once.
    enum Device {
        Ram(MemDevice),
        Disk(BlockClient),
    }

    impl BlockDevice for Device {
        fn block_count(&self) -> u64 {
            match self {
                Device::Ram(d) => d.block_count(),
                Device::Disk(d) => d.block_count(),
            }
        }
        fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.read(block, buf),
                Device::Disk(d) => d.read(block, buf),
            }
        }
        fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.write(block, buf),
                Device::Disk(d) => d.write(block, buf),
            }
        }
        fn flush(&mut self) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.flush(),
                Device::Disk(d) => d.flush(),
            }
        }
        fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.discard(block, count),
                Device::Disk(d) => d.discard(block, count),
            }
        }
    }

    /// The pool on the disk behind `block`, or `None` (with a console line saying why) when
    /// there is no disk or it may not or cannot be used.
    fn open_disk(block: Handle) -> Option<Service<Device>> {
        let say = |text: &str| {
            let _ = debug_write(text);
        };
        let mut disk = match BlockClient::open(block) {
            Ok(disk) => disk,
            Err(why) => {
                say("tfs-server: WARNING disk unavailable: ");
                say(why);
                say("\n");
                return None;
            }
        };
        let now = clock_get().unwrap_or(0);
        let disk_is_test = disk.auto_format();
        let kind = match classify(&mut disk) {
            Ok(kind) => kind,
            Err(_) => {
                say("tfs-server: WARNING disk read failed\n");
                return None;
            }
        };
        match kind {
            DiskKind::Tfs => match Service::mount(Device::Disk(disk), now) {
                Ok(service) => {
                    say("tfs-server: mounted TFS volume 'home' from disk\n");
                    if !disk_is_test {
                        // Every pool is unencrypted until 0.6 (docs/INSTALLER.md).
                        say(
                            "tfs-server: WARNING this disk is NOT encrypted (test install): \
                             anyone with the disk can read it\n",
                        );
                    }
                    Some(service)
                }
                Err(_) => {
                    say(
                        "tfs-server: WARNING the TFS pool on the disk could not be mounted; \
                         it is left untouched\n",
                    );
                    None
                }
            },
            DiskKind::Blank | DiskKind::Scratch if !disk.auto_format() => {
                say(
                    "tfs-server: WARNING the disk looks empty, but Toren never formats a real \
                     disk on its own (only the installer, after confirmation): not using it\n",
                );
                None
            }
            DiskKind::Blank | DiskKind::Scratch if disk.read_only() => {
                say("tfs-server: WARNING the disk is empty but read-only\n");
                None
            }
            DiskKind::Blank | DiskKind::Scratch => {
                say(if kind == DiskKind::Blank {
                    "tfs-server: the disk is empty: formatting it as a new TFS pool\n"
                } else {
                    "tfs-server: the disk is marked as a Toren scratch disk: formatting it as a new TFS pool\n"
                });
                match Service::create(Device::Disk(disk), seed(), now) {
                    Ok(service) => {
                        say("tfs-server: TFS volume 'home' created on disk\n");
                        Some(service)
                    }
                    Err(_) => {
                        say("tfs-server: WARNING formatting the disk failed\n");
                        None
                    }
                }
            }
            DiskKind::Other => {
                say(
                    "tfs-server: WARNING the disk holds other data (a partition table or \
                     file system): not using it\n",
                );
                None
            }
        }
    }

    fn open_pool(block: Option<Handle>) -> Option<Service<Device>> {
        let disk = block.and_then(open_disk);
        if disk.is_some() {
            return disk;
        }
        if block.is_some() {
            let _ =
                debug_write("tfs-server: WARNING files are kept in RAM and are lost at restart\n");
        }
        Service::create(
            Device::Ram(MemDevice::new(POOL_BLOCKS)),
            seed(),
            clock_get().unwrap_or(0),
        )
        .ok()
    }

    /// The pool and volume UUIDs and the directory-hash salt. RDRAND where the CPU has it,
    /// mixed with the clock; not yet the kernel key source a sealed pool will need (TODO(TFS-026), #284).
    fn seed() -> [u8; 32] {
        let mut x = clock_get().unwrap_or(0) ^ unsafe { core::arch::x86_64::_rdtsc() };
        let mut out = [0; 32];
        for chunk in out.chunks_mut(8) {
            // splitmix64
            x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            chunk.copy_from_slice(&(z ^ (z >> 31) ^ rdrand()).to_le_bytes());
        }
        out
    }

    /// One RDRAND value, or 0 without RDRAND or when it fails 10 times.
    fn rdrand() -> u64 {
        if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
            return 0;
        }
        let mut value = 0;
        for _ in 0..10 {
            // SAFETY: the CPU has RDRAND (checked above).
            if unsafe { core::arch::x86_64::_rdrand64_step(&mut value) } == 1 {
                return value;
            }
        }
        0
    }

    /// `DISKS`: the driver's `DESCRIBE` reply for `lsblk`.
    fn disks(block: Option<Handle>, payload: &[u8], out: &mut [u8]) -> (u32, usize) {
        let failure = |out: &mut [u8], code: u32| {
            if out.len() < 4 {
                return (FAILURE, 0);
            }
            out[..4].copy_from_slice(&code.to_le_bytes());
            (FAILURE, 4)
        };
        let (Some(block), Ok(from)) = (block, <[u8; 4]>::try_from(payload)) else {
            return failure(
                out,
                if block.is_none() {
                    protocol::ERR_NO_DISK
                } else {
                    ERR_MALFORMED
                },
            );
        };
        match crate::block::describe(block, u32::from_le_bytes(from), out) {
            Ok(len) => (protocol::DISKS, len),
            Err(_) => failure(out, protocol::ERR_DISK),
        }
    }

    /// Answer requests on `endpoint` with the rights of `access`, one at a time, each under
    /// the pool's lock.
    fn serve(endpoint: Endpoint, access: Access, block: Option<Handle>) -> Result<(), Error> {
        let now = || clock_get().unwrap_or(0);
        // The pool is set up before the first request is received, so the lines above come
        // before any client's output. Silent from here on: a line could land inside a captured
        // `ls --json`.
        let mut request = [0; MAX_MESSAGE];
        let mut reply = [0; MAX_MESSAGE];
        let failure = |out: &mut [u8], code: u32| {
            if out.len() < 4 {
                return (FAILURE, 0);
            }
            out[..4].copy_from_slice(&code.to_le_bytes());
            (FAILURE, 4)
        };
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
                Ok(p) if !has_caps && p.op == protocol::DISKS => {
                    match access::check(access, p.op, &[]) {
                        Ok(()) => disks(block, p.payload, out),
                        Err(code) => failure(out, code),
                    }
                }
                Ok(p) if !has_caps => {
                    with_service(|service| service.handle(access, p.op, p.payload, out, now()))?
                }
                _ => failure(out, ERR_MALFORMED),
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
