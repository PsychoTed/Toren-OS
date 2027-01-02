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
//!
//! An encrypted pool (TFS key slots) stays **locked** until a secret arrives on a third
//! endpoint, `tfs-unlock` (`UNLOCK`, `POOL_STATE`); until then every file request fails with
//! `ERR_LOCKED`, and the files are never silently kept in RAM instead. Argon2id may use at most
//! the memory the kernel passes as `argon2-kib=<KiB>` in the arguments (from the free RAM at
//! boot); its working memory is mapped for the unlock only (`heap`).
//!
//! A fourth endpoint, `tfs-powerbox`, is for the powerbox alone (ADR-0037): unbadged, it has
//! the path ops of `tfs` plus `GRANT`, which records a grant on one file or folder and answers
//! with a send capability on the same endpoint carrying a new badge. Calls through such a
//! capability reach only that object ([`service::objects`]).
//!
//! An endpoint `tfs-apps` serves the worker that starts installed apps from the desktop, and reaches
//! what that takes and nothing else. The package service has a sender there too, with a badge, and gets
//! the folder `/apps` ([`access`], ADR-0065).
//!
//! `TREE` on `tfs` makes one more endpoint per client, for one folder with everything in it
//! ([`service::trees`]). The server learns from the endpoint when the client is gone.
#![cfg_attr(any(target_os = "none", toren), no_std)]
#![cfg_attr(any(target_os = "none", toren), no_main)]

extern crate alloc;

#[cfg(not(any(target_os = "none", toren)))]
extern crate std;

/// On the build host this program makes a pool for a disk image (tools/pi5-image.sh).
#[cfg(not(any(target_os = "none", toren)))]
fn main() -> std::process::ExitCode {
    make::main()
}

#[cfg(not(any(target_os = "none", toren)))]
mod make;

#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod protocol;

#[cfg(any(test, any(target_os = "none", toren)))]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;

#[cfg_attr(not(any(target_os = "none", toren)), allow(dead_code))]
// only the host tests use it there
mod access;
#[cfg(any(test, target_os = "none", toren))]
mod ahead;
#[cfg(any(test, target_os = "none", toren))]
mod behind;
#[cfg(any(target_os = "none", toren))]
mod block;
#[cfg(any(target_os = "none", toren))]
mod hand;
#[cfg_attr(not(any(target_os = "none", toren)), allow(dead_code))]
// only the host tests use it there
mod service;

#[cfg(any(target_os = "none", toren))]
#[path = "../../security-version.rs"]
mod security_version;

#[cfg(any(target_os = "none", toren))]
mod heap;
#[cfg(any(target_os = "none", toren))]
mod shared;
#[cfg(any(test, target_os = "none", toren))]
mod together;

/// The client of the file trees, for the tests.
#[cfg(all(test, not(any(target_os = "none", toren))))]
#[path = "../../linux-runtime/src/files.rs"]
mod files;

#[cfg(all(test, not(any(target_os = "none", toren))))]
mod peak;

#[cfg(any(target_os = "none", toren))]
mod target {
    use crate::access::{self, Access};
    use crate::ahead::ReadsAhead;
    use crate::behind::Behind;
    use crate::block::BlockClient;
    use crate::hand::{self, TwoHands};
    use crate::protocol::{
        self, ERR_MALFORMED, FAILURE, SHARED_BYTES, TREE_COUNTS, TREE_DOOR, TREE_MAP, TREE_PAGES,
        TREE_READ, TREE_READ_SHARED, TREE_WRITE, TREE_WRITE_SHARED,
    };
    use crate::service::kept::Look;
    use crate::service::{
        CHUNK_LOG2, DiskKind, POOL_BLOCKS, Service, classify, objects::Answer, parse_unlock,
        sealed, shipped::Asset, trees::MAX_TREES, unlock_code, unlock_limits,
    };
    use crate::shared::Buffers;
    use crate::together::WritesTogether;
    use alloc::boxed::Box;
    use alloc::vec::Vec;
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, RandomQuality,
        clock_get, debug_write, exit, file_time_ns, random_fill,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at},
    };
    use tfs::crypto::{Entropy, EntropyError};
    use tfs::dev::{BlockDevice, IoError, MemDevice};

    libtoren::entry!(run);

    /// The serving threads' stacks. TFS keeps block buffers on the stack; the startup stack
    /// (16 KiB, docs/ABI.md) is too small for it. One unmapped guard page lies below each.
    /// The second serves `tfs-settings` and exists only when the kernel gives that endpoint.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 256 * 1024;
    const SETTINGS_STACK_BASE: u64 = STACK_BASE + STACK_SIZE + 0x1000;
    /// The `tfs-unlock` thread's stack.
    const UNLOCK_STACK_BASE: u64 = SETTINGS_STACK_BASE + STACK_SIZE + 0x1000;
    /// The `tfs-powerbox` thread's stack.
    const POWERBOX_STACK_BASE: u64 = UNLOCK_STACK_BASE + STACK_SIZE + 0x1000;

    /// The stack of the thread for the trees.
    const TREES_STACK_BASE: u64 = POWERBOX_STACK_BASE + STACK_SIZE + 0x1000;
    /// The `tfs-secrets` thread's stack.
    const SECRETS_STACK_BASE: u64 = TREES_STACK_BASE + STACK_SIZE + 0x1000;
    /// The `tfs-apps` thread's stack.
    const APPS_STACK_BASE: u64 = SECRETS_STACK_BASE + STACK_SIZE + 0x1000;

    /// The stack of the thread in `hand.rs`.
    const HAND_STACK_BASE: u64 = APPS_STACK_BASE + STACK_SIZE + 0x1000;
    const HAND_STACK_SIZE: u64 = 32 * 1024;

    /// Handles set by `run` before the serving threads exist: `tfs`, `block` and
    /// `tfs-settings` (0: none), and the lock (a notification, see [`with_service`]).
    static TFS: AtomicU32 = AtomicU32::new(0);
    static BLOCK: AtomicU32 = AtomicU32::new(0);
    static SETTINGS: AtomicU32 = AtomicU32::new(0);
    static LOCK: AtomicU32 = AtomicU32::new(0);
    /// The `tfs-unlock` endpoint (0: none).
    static UNLOCK: AtomicU32 = AtomicU32::new(0);
    /// The `tfs-powerbox` endpoint (0: none).
    static POWERBOX: AtomicU32 = AtomicU32::new(0);
    /// The `tfs-secrets` endpoint (0: none).
    static SECRETS: AtomicU32 = AtomicU32::new(0);
    /// The `tfs-apps` endpoint (0: none).
    static APPS: AtomicU32 = AtomicU32::new(0);
    /// Raised for the trees' thread: [`bit_of`] a tree when it has a request or lost its client, or one came through its doors (0:
    /// there is no such thread).
    static TREES: AtomicU32 = AtomicU32::new(0);
    /// Above the number of every tree there is. Changed under the lock.
    static TREES_END: AtomicUsize = AtomicUsize::new(0);
    /// So many bits there are for trees, and as many for their doors. Trees whose numbers differ by a multiple of this share theirs. A new
    /// one takes the lowest free number, so none do while there are no more than this.
    const TREE_BITS: usize = 30;
    /// Raised by the kernel when a program waits for memory that is kept here.
    const MEMORY: u64 = 1 << 61;
    const _: () = assert!(MEMORY >= 1 << (2 * TREE_BITS));

    /// The number of the bit in [`TREES`] for a tree, or for its doors.
    fn bit_of(id: usize, doors: bool) -> usize {
        id % TREE_BITS + if doors { TREE_BITS } else { 0 }
    }

    /// The trees that one of the bits in `ready` can be for.
    fn trees_of(ready: u64, doors: bool) -> impl Iterator<Item = usize> {
        let all = 0..TREES_END.load(Ordering::Acquire);
        all.filter(move |id| ready & (1 << bit_of(*id, doors)) != 0)
    }
    /// Argon2id memory this program may use, in KiB (`argon2-kib=` argument; 0: none).
    static ARGON2_KIB: AtomicU32 = AtomicU32::new(0);

    /// The logo for `/system/assets`. The desktop draws it from its own copy.
    static LOGO: &[u8] = include_bytes!("../../../assets/logo/wallpaper-logo.png");
    /// Where the wallpaper's boot module is mapped, and its length (0: none).
    const WALLPAPER_BASE: u64 = 0x5000_0000;
    static WALLPAPER: AtomicU32 = AtomicU32::new(0);
    /// Not 0: the user started Toren without their changes to the system (`original=` argument).
    static ORIGINAL: AtomicU32 = AtomicU32::new(0);

    /// What every service needs, however its pool was opened.
    fn set_up(service: &mut Service<Device>) {
        service.set_random(seed);
        service.set_logger(|line| {
            let _ = debug_write(line);
        });
        service.set_clock(|| clock_get().unwrap_or(u64::MAX));
        service.use_changes(ORIGINAL.load(Ordering::Acquire) == 0);
        service.show_assets(assets());
    }

    /// What `/system/assets` shows.
    fn assets() -> Vec<Asset> {
        let mut assets = alloc::vec![Asset {
            name: b"logo.png",
            data: LOGO,
        }];
        let len = WALLPAPER.load(Ordering::Acquire) as usize;
        if len != 0 {
            // SAFETY: `map_wallpaper` mapped at least `len` bytes there, read only and for good, before
            // any other thread existed. The kernel filled them before this program started.
            let data = unsafe {
                core::slice::from_raw_parts(libtoren::window(WALLPAPER_BASE) as *const u8, len)
            };
            assets.push(Asset {
                name: b"wallpaper.png",
                data,
            });
        }
        assets
    }

    /// Map the boot module `wallpaper`, `len` bytes long, for [`assets`].
    fn map_wallpaper(start: &Startup<'_>, len: u32) -> Result<(), Error> {
        let Some(handle) = start.capability("wallpaper").filter(|_| len != 0) else {
            return Ok(());
        };
        // SAFETY: nothing else is mapped near this range, and it stays mapped.
        let pages =
            unsafe { libtoren::mem_map_object(handle, libtoren::window(WALLPAPER_BASE), false) }?;
        if pages < u64::from(len).div_ceil(4096) {
            return Err(Error::InvalidArgument);
        }
        WALLPAPER.store(len, Ordering::Release);
        Ok(())
    }

    /// The pool, shared by the serving threads. Set once by the `tfs` thread, before it
    /// first releases [`LOCK`]; used only while holding it.
    struct Pool {
        /// The mounted pool; `None` while locked (or after a failed remount).
        service: Option<Service<Device>>,
        /// The disk of a locked encrypted pool, waiting for `UNLOCK`.
        locked: Option<Device>,
        /// What the trees are served on, by number.
        trees: [Option<OwnedHandle>; MAX_TREES],
        /// What the doors of each tree are served on, once it has one. The badge is the door.
        doors: [Option<OwnedHandle>; MAX_TREES],
    }
    struct Shared(UnsafeCell<Pool>);
    // SAFETY: every access holds the lock (`with_pool`), which only one thread can hold.
    unsafe impl Sync for Shared {}
    static POOL: Shared = Shared(UnsafeCell::new(Pool {
        service: None,
        locked: None,
        trees: NO_TREES,
        doors: NO_TREES,
    }));
    const NO_TREES: [Option<OwnedHandle>; MAX_TREES] = [const { None }; MAX_TREES];

    /// The bit in [`TREES`] that says that files are to be removed.
    const TO_REMOVE: u64 = 1 << (2 * TREE_BITS);
    /// The kernel's bit there: the shell or the desktop has run for a while (`FILES_WORK` in kernel/src/fs.rs).
    const WORKS: u64 = 1 << 63;
    /// The disk has flushed what it was given ([`hand::tell`]).
    const FLUSHED: u64 = MEMORY << 1;
    const _: () = assert!(TO_REMOVE < MEMORY && FLUSHED < WORKS);
    /// It has come. If the disk is locked then, the security version is kept when it is unlocked.
    static HAS_WORKED: AtomicBool = AtomicBool::new(false);

    /// The running version's. In the QEMU case `update-file` one has a later number.
    const SECURITY: u32 =
        crate::security_version::SECURITY_VERSION + cfg!(feature = "test-security") as u32;

    /// The lock bit in [`LOCK`]: set while the lock is free.
    const FREE: u64 = 1;

    /// Run `f` on the pool while holding the lock. The lock is a notification used as a
    /// binary semaphore: `wait` takes the bit atomically (so one waiter wins and the others
    /// sleep), `signal` puts it back. The threads sleep in `recv`, not here, so the kernel's
    /// readiness and shutdown checks (`has_receiver`, `closed_and_idle`) see them as they
    /// saw the single thread before.
    fn with_pool<R>(f: impl FnOnce(&mut Pool) -> R) -> Result<R, Error> {
        let lock = Notification(Handle::from_raw(LOCK.load(Ordering::Acquire))?);
        lock.wait(Deadline::Never)?;
        // SAFETY: this thread holds the lock (see `Shared`).
        let pool = unsafe { &mut *POOL.0.get() };
        let result = f(pool);
        if let Some(service) = &mut pool.service {
            service.tell_changes();
        }
        let service = pool.service.as_mut();
        let more_to_remove = service.is_some_and(|service| service.more_to_remove());
        lock.signal(FREE)?;
        // Without that thread the next mount removes it.
        if more_to_remove && let Ok(wake) = Handle::from_raw(TREES.load(Ordering::Acquire)) {
            let _ = Notification(wake).signal(TO_REMOVE);
        }
        Ok(result)
    }

    /// The kernel's random generator (ABI 0.25) for TFS's nonces, salts and new key
    /// generations. A generator seeded by timing jitter alone is accepted for a pool that
    /// already exists (AES-GCM-SIV stays safe with repeated nonces), with a console warning
    /// once; new keys for a new pool are made by the installer, which refuses that case.
    struct KernelEntropy;

    impl Entropy for KernelEntropy {
        fn fill(&mut self, buf: &mut [u8]) -> Result<(), EntropyError> {
            static WARNED: AtomicU32 = AtomicU32::new(0);
            for chunk in buf.chunks_mut(256) {
                match random_fill(chunk) {
                    Ok(RandomQuality::Hardware) => {}
                    Ok(RandomQuality::JitterOnly) => {
                        if WARNED.swap(1, Ordering::Relaxed) == 0 {
                            let _ = debug_write(
                                "tfs-server: WARNING no hardware random source: nonces from timing jitter only\n",
                            );
                        }
                    }
                    Err(_) => return Err(EntropyError),
                }
            }
            Ok(())
        }
    }

    /// The pool's state for `POOL_STATE`.
    fn state(pool: &Pool) -> u8 {
        match (&pool.service, &pool.locked) {
            (_, Some(_)) => protocol::STATE_LOCKED,
            (Some(s), None) => s.state(),
            _ => protocol::STATE_RAM,
        }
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
        UNLOCK.store(
            start.capability("tfs-unlock").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        POWERBOX.store(
            start.capability("tfs-powerbox").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        SECRETS.store(
            start.capability("tfs-secrets").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        APPS.store(
            start.capability("tfs-apps").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        let argument = |name: &str| {
            let mut args = start.args().split(' ');
            args.find_map(|a| a.strip_prefix(name))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0)
        };
        TREES.store(
            start.capability("works").map_or(0, |h| h.raw()),
            Ordering::Release,
        );
        ARGON2_KIB.store(argument("argon2-kib="), Ordering::Release);
        ORIGINAL.store(argument("original="), Ordering::Release);
        if map_wallpaper(&start, argument("wallpaper=")).is_err() {
            let _ = debug_write("tfs-server: WARNING the wallpaper is not shown as a file\n");
        }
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
        if unsafe {
            start_thread(
                libtoren::window(STACK_BASE),
                serve_start as *const () as u64,
            )
        }
        .is_err()
        {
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
        unsafe { start_small_thread(base, STACK_SIZE, entry) }
    }

    /// # Safety
    /// As [`start_thread`], with a stack of `size` bytes.
    unsafe fn start_small_thread(base: u64, size: u64, entry: u64) -> Result<u64, Error> {
        // SAFETY: see the function's contract.
        unsafe {
            libtoren::mem_map(base, size, crate::heap::MAP_WRITE)
                .and_then(|_| libtoren::thread_create(entry, base + size, 0))
        }
    }

    libtoren::thread_entry!("tfs_serve_start", serve_main);
    libtoren::thread_entry!("tfs_settings_start", settings_main);
    libtoren::thread_entry!("tfs_unlock_start", unlock_main);
    libtoren::thread_entry!("tfs_powerbox_start", powerbox_main);
    libtoren::thread_entry!("tfs_trees_start", trees_main);
    libtoren::thread_entry!("tfs_secrets_start", secrets_main);
    libtoren::thread_entry!("tfs_apps_start", apps_main);
    libtoren::thread_entry!("tfs_hand_start", hand::main);
    unsafe extern "C" {
        #[link_name = "tfs_serve_start"]
        fn serve_start();
        #[link_name = "tfs_settings_start"]
        fn settings_start();
        #[link_name = "tfs_unlock_start"]
        fn unlock_start();
        #[link_name = "tfs_powerbox_start"]
        fn powerbox_start();
        #[link_name = "tfs_trees_start"]
        fn trees_start();
        #[link_name = "tfs_secrets_start"]
        fn secrets_start();
        #[link_name = "tfs_apps_start"]
        fn apps_start();
        #[link_name = "tfs_hand_start"]
        fn hand_start();
    }

    /// The `tfs` thread: open the pool, start the `tfs-settings` thread if there is that
    /// endpoint, then serve ordinary clients.
    extern "C" fn serve_main(_: u64) -> ! {
        let block = Handle::from_raw(BLOCK.load(Ordering::Acquire)).ok();
        let served = Handle::from_raw(TFS.load(Ordering::Acquire)).and_then(|endpoint| {
            let pool = match open_pool(block) {
                Some(Opened::Service(mut service)) => {
                    set_up(&mut service);
                    Pool {
                        service: Some(*service),
                        locked: None,
                        trees: NO_TREES,
                        doors: NO_TREES,
                    }
                }
                Some(Opened::Locked(device)) => Pool {
                    service: None,
                    locked: Some(device),
                    trees: NO_TREES,
                    doors: NO_TREES,
                },
                None => {
                    let _ = debug_write("tfs-server: FAIL could not create the RAM pool\n");
                    return Err(Error::NoMemory);
                }
            };
            let locked = pool.locked.is_some();
            // SAFETY: the lock was created taken and nobody has released it yet, so this
            // thread holds it.
            unsafe { *POOL.0.get() = pool };
            let lock = Notification(Handle::from_raw(LOCK.load(Ordering::Acquire))?);
            lock.signal(FREE)?;
            if Handle::from_raw(SETTINGS.load(Ordering::Acquire)).is_ok() {
                // SAFETY: the range is reserved for this stack and owned by the new thread.
                let started = unsafe {
                    start_thread(libtoren::window(SETTINGS_STACK_BASE), settings_start as *const () as u64)
                };
                if started.is_err() {
                    // Settings fall back to their defaults; files keep working.
                    let _ = debug_write("tfs-server: WARNING no thread for settings\n");
                }
            }
            if Handle::from_raw(UNLOCK.load(Ordering::Acquire)).is_ok() {
                // SAFETY: the range is reserved for this stack and owned by the new thread.
                let started =
                    unsafe { start_thread(libtoren::window(UNLOCK_STACK_BASE), unlock_start as *const () as u64) };
                if started.is_err() && locked {
                    let _ = debug_write(
                        "tfs-server: WARNING no thread for unlocking: the pool stays locked\n",
                    );
                }
            } else if locked {
                let _ = debug_write(
                    "tfs-server: WARNING nothing can unlock the pool in this boot (no unlock endpoint)\n",
                );
            }
            if Handle::from_raw(POWERBOX.load(Ordering::Acquire)).is_ok() {
                // SAFETY: the range is reserved for this stack and owned by the new thread.
                let started = unsafe {
                    start_thread(libtoren::window(POWERBOX_STACK_BASE), powerbox_start as *const () as u64)
                };
                if started.is_err() {
                    // Apps cannot open files; everything else keeps working.
                    let _ = debug_write("tfs-server: WARNING no thread for the powerbox\n");
                }
            }
            if Handle::from_raw(SECRETS.load(Ordering::Acquire)).is_ok() {
                // SAFETY: the range is reserved for this stack and owned by the new thread.
                let started = unsafe {
                    start_thread(libtoren::window(SECRETS_STACK_BASE), secrets_start as *const () as u64)
                };
                if started.is_err() {
                    // Wi-Fi networks are not remembered; everything else keeps working.
                    let _ = debug_write("tfs-server: WARNING no thread for the secrets\n");
                }
            }
            if Handle::from_raw(APPS.load(Ordering::Acquire)).is_ok() {
                // SAFETY: the range is reserved for this stack and owned by the new thread.
                let started =
                    unsafe { start_thread(libtoren::window(APPS_STACK_BASE), apps_start as *const () as u64) };
                if started.is_err() {
                    // The Apps menu has no installed apps; everything else keeps working.
                    let _ = debug_write("tfs-server: WARNING no thread for installed apps\n");
                }
            }
            if start_trees().is_err() {
                // Linux programs cannot start; everything else keeps working.
                let _ = debug_write("tfs-server: WARNING no thread for file trees\n");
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

    /// The `tfs-secrets` thread: serve `vm-host`, only in the directory for secrets.
    extern "C" fn secrets_main(_: u64) -> ! {
        let served = Handle::from_raw(SECRETS.load(Ordering::Acquire))
            .and_then(|endpoint| serve(Endpoint(endpoint), Access::Secrets, None));
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL secrets endpoint\n");
        }
        // Ordinary clients keep their service.
        libtoren::thread_exit()
    }

    /// The `tfs-apps` thread: serve the worker that starts installed apps, and only for that.
    extern "C" fn apps_main(_: u64) -> ! {
        let served = Handle::from_raw(APPS.load(Ordering::Acquire))
            .and_then(|endpoint| serve(Endpoint(endpoint), Access::Apps, None));
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL installed apps endpoint\n");
        }
        // Ordinary clients keep their service.
        libtoren::thread_exit()
    }

    /// The `tfs-unlock` thread: `POOL_STATE` and `UNLOCK`, nothing else.
    extern "C" fn unlock_main(_: u64) -> ! {
        let served = Handle::from_raw(UNLOCK.load(Ordering::Acquire))
            .and_then(|endpoint| serve_unlock(Endpoint(endpoint)));
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL unlock endpoint\n");
        }
        // Ordinary clients keep their service.
        libtoren::thread_exit()
    }

    /// The `tfs-powerbox` thread: the powerbox's requests and every granted capability's.
    extern "C" fn powerbox_main(_: u64) -> ! {
        let served = Handle::from_raw(POWERBOX.load(Ordering::Acquire))
            .and_then(|endpoint| serve_powerbox(Endpoint(endpoint)));
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL powerbox endpoint\n");
        }
        // Ordinary clients keep their service.
        libtoren::thread_exit()
    }

    /// Answer requests on `tfs-powerbox`. The badge of the capability a call came through
    /// decides what it may do (`Service::handle_powerbox`). A new grant's capability is minted
    /// here, send-only and transferable (the powerbox passes it on to the app), and moved to
    /// the caller with the reply; if that fails, the grant is removed again.
    fn serve_powerbox(endpoint: Endpoint) -> Result<(), Error> {
        let now = file_time_ns;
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
            let badge = token.badge();
            let capacity = token.capacity().max(HEADER_SIZE);
            let out = &mut reply[HEADER_SIZE..capacity];
            let answer = match (protocol::decode(message.bytes()), badge) {
                (Ok(p), Ok(badge)) if !has_caps => with_pool(|pool| match &mut pool.service {
                    Some(service) => service.handle_powerbox(badge, p.op, p.payload, out, now()),
                    None => {
                        let code = if pool.locked.is_some() {
                            protocol::ERR_LOCKED
                        } else {
                            protocol::ERR_INTERNAL
                        };
                        let (op, len) = failure(out, code);
                        Answer {
                            op,
                            len,
                            mint: None,
                        }
                    }
                })?,
                _ => {
                    let (op, len) = failure(out, ERR_MALFORMED);
                    Answer {
                        op,
                        len,
                        mint: None,
                    }
                }
            };
            let (mut op, mut len) = (answer.op, answer.len);
            let minted = match answer.mint {
                Some(badge) => {
                    let minted =
                        endpoint.mint(libtoren::rights::SEND, libtoren::flags::TRANSFERABLE, badge);
                    if minted.is_err() {
                        forget_grant(badge)?;
                        (op, len) = failure(out, protocol::ERR_INTERNAL);
                    }
                    minted.ok().map(|h| (badge, h))
                }
                None => None,
            };
            let mut answer = Message::new(&mut reply)?;
            if HEADER_SIZE + len <= token.capacity() {
                let size = protocol::encode(answer.buffer_mut(), op, len)
                    .map_err(|_| Error::InvalidArgument)?;
                answer.set_len(size)?;
            }
            if let Some((_, handle)) = &minted {
                answer.push_cap(handle.handle())?;
            }
            let sent = token.reply(answer);
            if let Some((badge, handle)) = minted {
                if sent.is_err() {
                    // Not delivered (or the caller is gone): nobody can use the grant. Dropping
                    // `handle` closes it if it did not move; a moved one's old generation is
                    // never reused, so closing it is harmless.
                    forget_grant(badge)?;
                }
                drop(handle);
            }
            match sent {
                Ok(()) | Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn start_trees() -> Result<(), Error> {
        // The kernel's says when the system works ([`WORKS`]), if it was started from its own disk.
        let wake = match Handle::from_raw(TREES.load(Ordering::Acquire)) {
            Ok(_) => None,
            Err(_) => Some(Notification::create()?),
        };
        if let Some(wake) = &wake {
            TREES.store(wake.handle().raw(), Ordering::Release);
        }
        // SAFETY: the range is reserved for this stack and owned by the new thread.
        unsafe {
            let started = start_thread(
                libtoren::window(TREES_STACK_BASE),
                trees_start as *const () as u64,
            );
            if started.is_err() {
                TREES.store(0, Ordering::Release);
            }
            started?;
        }
        // Kept for the process's life.
        core::mem::forget(wake);
        Ok(())
    }

    /// `TREE`, `TREE_TO_READ`, `TREE_FOR_APP` and `TREE_OF_HOME` (`op`): a new endpoint for the folder, and the capability to send there.
    fn open_tree(
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<(usize, Option<OwnedHandle>), Error> {
        let root = Endpoint::create()?;
        let receiver = root.handle().derive(libtoren::rights::RECEIVE, 0)?;
        let sender = root.handle().derive(
            libtoren::rights::SEND | libtoren::rights::GRANT,
            libtoren::flags::TRANSFERABLE,
        )?;
        // `GRANT`: `TREE_WRITE_SHARED` carries memory. Only the client can send now, so the endpoint tells when it is gone.
        drop(root);
        with_pool(|pool| {
            let refuse = |out: &mut [u8], code| Ok((failure(out, code).1, None));
            // Read under the lock, so that no tree is opened after its thread has ended.
            let Ok(wake) = Handle::from_raw(TREES.load(Ordering::Acquire)) else {
                return refuse(out, protocol::ERR_INTERNAL);
            };
            let Some(service) = &mut pool.service else {
                let locked = pool.locked.is_some();
                let code = if locked {
                    protocol::ERR_LOCKED
                } else {
                    protocol::ERR_INTERNAL
                };
                return refuse(out, code);
            };
            let Some(id) = pool.trees.iter().position(Option::is_none) else {
                return refuse(out, protocol::ERR_GRANTS_FULL);
            };
            let Some(answer) = out.first_chunk_mut() else {
                return Err(Error::InvalidArgument);
            };
            let now = file_time_ns();
            let opened = match op {
                protocol::TREE_OF_HOME => service.open_home_tree(id, payload, now),
                protocol::TREE_FOR_APP => service.open_app_tree(id, payload, now),
                _ => service.open_tree(id, payload, now, op == protocol::TREE_TO_READ),
            };
            let node = match opened {
                Ok(node) => node,
                Err(code) => return refuse(out, code),
            };
            if let Err(e) =
                Endpoint(receiver.handle()).bind(Some((Notification(wake), 1 << bit_of(id, false))))
            {
                service.close_tree(id);
                return Err(e);
            }
            pool.trees[id] = Some(receiver);
            TREES_END.fetch_max(id + 1, Ordering::AcqRel);
            *answer = node.to_le_bytes();
            Ok((8, Some(sender)))
        })?
    }

    /// The trees' thread.
    extern "C" fn trees_main(_: u64) -> ! {
        let served = Handle::from_raw(TREES.load(Ordering::Acquire))
            .and_then(|wake| serve_trees(Notification(wake)));
        if served.is_err() {
            let _ = debug_write("tfs-server: FAIL file trees\n");
        }
        // Ordinary clients keep their service. Those of the trees must not wait for answers that never
        // come: without a receiver, their calls fail.
        let _ = with_pool(|pool| {
            TREES.store(0, Ordering::Release);
            (pool.trees, pool.doors) = (NO_TREES, NO_TREES);
            if let Some(service) = &mut pool.service {
                (0..MAX_TREES).for_each(|id| service.close_tree(id));
            }
        });
        libtoren::thread_exit()
    }

    /// While parts of files are kept, so often somebody looks whether there is still plenty of memory.
    const LOOK_AFTER_NS: u64 = 2_000_000_000;

    /// Serve every tree, and save their changes when they have waited long enough.
    fn serve_trees(wake: Notification) -> Result<(), Error> {
        let mut request = [0; MAX_MESSAGE];
        let mut reply = [0; MAX_MESSAGE];
        let mut buffers = Buffers::default();
        hand::tell(wake.0, FLUSHED);
        let (mut save_at, mut look_at) = (None, None);
        // The mount may have left some, before this thread could be told.
        let mut remove_at = Some(clock_get()?);
        loop {
            let next: Option<u64> = [save_at, look_at, remove_at].into_iter().flatten().min();
            let deadline = next.map_or(Deadline::Never, Deadline::At);
            let ready = match wake.wait(deadline) {
                Ok(bits) => bits,
                Err(Error::TimedOut) => 0,
                Err(e) => return Err(e),
            };
            for id in trees_of(ready, false) {
                serve_tree(id, false, &mut request, &mut reply, &mut buffers)?;
            }
            // After the clients, who say what the doors lead to.
            for id in trees_of(ready, true) {
                serve_tree(id, true, &mut request, &mut reply, &mut buffers)?;
            }
            let now = clock_get()?;
            let may_wait = with_pool(|pool| {
                let service = pool.service.as_mut()?;
                // The clients are told in their next request if any of this fails.
                if save_at.is_some_and(|at| now >= at) {
                    let _ = service.start_saving();
                }
                service.go_on_saving();
                service.may_wait_ns()
            })?;
            save_at = may_wait.map(|ns| {
                let latest = now.saturating_add(ns);
                save_at
                    .filter(|at| now < *at)
                    .map_or(latest, |at| at.min(latest))
            });
            if ready & WORKS != 0 {
                HAS_WORKED.store(true, Ordering::Release);
                with_pool(|pool| {
                    if let Some(service) = &mut pool.service {
                        service.system_works(SECURITY);
                    }
                })?;
            }
            if ready & TO_REMOVE != 0 {
                remove_at.get_or_insert(now);
            }
            if remove_at.is_some_and(|at| now >= at) {
                let more = with_pool(|pool| {
                    let service = pool.service.as_mut();
                    service.is_some_and(|service| service.remove_step())
                })?;
                // Half of the time is for the clients, who wait for a step as long as it takes.
                let end = clock_get()?;
                remove_at = more.then(|| end.saturating_add(end.saturating_sub(now)));
            }
            // The pages of files that are kept to lend are memory that programs may need.
            if ready & MEMORY != 0 || look_at.is_none_or(|at| now >= at) {
                let look = with_pool(|pool| {
                    let service = pool.service.as_mut();
                    service.map_or(Look::Never, |s| {
                        s.keeps_parts(|| crate::shared::has_room(wake.0, MEMORY))
                    })
                })?;
                look_at = match look {
                    Look::Never => None,
                    Look::Later => Some(now.saturating_add(LOOK_AFTER_NS)),
                    Look::Now => Some(now),
                };
            }
        }
    }

    /// Answer what waits on tree `id`, or on its doors, but let the others have their turn too.
    fn serve_tree(
        id: usize,
        doors: bool,
        request: &mut [u8],
        reply: &mut [u8],
        buffers: &mut Buffers,
    ) -> Result<(), Error> {
        const TURN: usize = 64;
        let endpoint = with_pool(|pool| {
            let served = if doors { &pool.doors } else { &pool.trees };
            served[id].as_ref().map(OwnedHandle::handle)
        })?;
        let Some(endpoint) = endpoint else {
            return Ok(());
        };
        for _ in 0..TURN {
            let mut message = Message::new(request)?;
            let mut token = match Endpoint(endpoint).recv(&mut message, Deadline::Now) {
                Ok(token) => token,
                Err(Error::WouldBlock) => return Ok(()),
                Err(Error::PeerDead) => {
                    return with_pool(|pool| {
                        (pool.trees[id], pool.doors[id]) = (None, None);
                        if let Some(service) = &mut pool.service {
                            service.close_tree(id);
                        }
                        let last = pool.trees.iter().rposition(Option::is_some);
                        TREES_END.store(last.map_or(0, |last| last + 1), Ordering::Release);
                        if last.is_none() {
                            buffers.clear();
                        }
                    });
                }
                Err(e) => return Err(e),
            };
            let mut caps = message.caps().map(OwnedHandle::from_received);
            let sent = caps.next();
            let has_more = caps.map(drop).count() > 0;
            let capacity = token.capacity().max(HEADER_SIZE);
            let out = &mut reply[HEADER_SIZE..capacity];
            // A capability for the answer.
            let mut given = None;
            let allowed = match protocol::decode(message.bytes()) {
                // Only that one comes with a capability.
                Ok(p) if !has_more && sent.is_some() == (p.op == TREE_WRITE_SHARED) => {
                    let door = if doors { Some(token.badge()?) } else { None };
                    with_pool(|pool| {
                        let service = pool.service.as_ref().ok_or(protocol::ERR_INTERNAL)?;
                        service.check(id, door, p.op, p.payload).map(|()| p)
                    })?
                }
                _ => Err(ERR_MALFORMED),
            };
            let (op, len) = match allowed {
                Ok(p) if p.op == TREE_DOOR => {
                    let (op, len, door) = open_door(id, out)?;
                    given = door;
                    (op, len)
                }
                Ok(p) if p.op == TREE_READ_SHARED => {
                    let (op, len, object) = read_shared(id, p.payload, out, buffers)?;
                    given = object;
                    (op, len)
                }
                Ok(p) if p.op == TREE_WRITE_SHARED => {
                    write_shared(id, p.payload, sent.as_ref(), out, buffers)?
                }
                Ok(p) if p.op == TREE_MAP => {
                    let (op, len, object) = map_part(id, p.payload, out)?;
                    given = object;
                    (op, len)
                }
                Ok(p) if p.op == TREE_COUNTS => {
                    let (op, len, object) = lend_counts(id, p.payload, out)?;
                    given = object;
                    (op, len)
                }
                Ok(p) if p.op == TREE_PAGES => {
                    let (op, len, object) = lend_part(id, p.payload, out, buffers)?;
                    given = object;
                    (op, len)
                }
                Ok(p) => tree_request(id, p.op, p.payload, out)?,
                Err(code) => failure(out, code),
            };
            let mut answer = Message::new(reply)?;
            if HEADER_SIZE + len <= token.capacity() {
                let size = protocol::encode(answer.buffer_mut(), op, len)
                    .map_err(|_| Error::InvalidArgument)?;
                answer.set_len(size)?;
                if let Some(given) = &given {
                    answer.push_cap(given.handle())?;
                }
            }
            match token.reply(answer) {
                Ok(()) | Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
        // Look at this one again: the kernel raises the bit only for what comes from now on.
        Notification(Handle::from_raw(TREES.load(Ordering::Acquire))?)
            .signal(1 << bit_of(id, doors))
    }

    /// `TREE_DOOR`. All doors of a tree have one endpoint. The server keeps the right to send there, so it does
    /// not tell when nobody else has it: the doors go with the tree.
    fn open_door(id: usize, out: &mut [u8]) -> Result<(u32, usize, Option<OwnedHandle>), Error> {
        let opened = with_pool(|pool| {
            let service = pool.service.as_mut().ok_or(protocol::ERR_INTERNAL)?;
            let door = service.open_door(id)?;
            let minted = mint_door(&mut pool.doors[id], id, door);
            if minted.is_err() {
                service.close_door(id, door)?;
            }
            // Without room for one more capability.
            Ok((door, minted.map_err(|_| protocol::ERR_GRANTS_FULL)?))
        })?;
        match (opened, out.first_chunk_mut()) {
            (Ok((door, sender)), Some(answer)) => {
                *answer = door.to_le_bytes();
                Ok((TREE_DOOR, 8, Some(sender)))
            }
            (opened, _) => {
                let code = opened.err().unwrap_or(protocol::ERR_INTERNAL);
                let (op, len) = failure(out, code);
                Ok((op, len, None))
            }
        }
    }

    fn mint_door(
        endpoint: &mut Option<OwnedHandle>,
        id: usize,
        door: u64,
    ) -> Result<OwnedHandle, Error> {
        if endpoint.is_none() {
            let new = Endpoint::create()?;
            let wake = Notification(Handle::from_raw(TREES.load(Ordering::Acquire))?);
            Endpoint(new.handle()).bind(Some((wake, 1 << bit_of(id, true))))?;
            *endpoint = Some(new);
        }
        let endpoint = endpoint.as_ref().ok_or(Error::InvalidArgument)?;
        // Without `GRANT`, and so without `TREE_WRITE_SHARED`: whoever is locked in sends no capabilities.
        let (send, pass_on) = (libtoren::rights::SEND, libtoren::flags::TRANSFERABLE);
        Endpoint(endpoint.handle()).mint(send, pass_on, door)
    }

    fn tree_request(
        id: usize,
        op: u32,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<(u32, usize), Error> {
        with_pool(|pool| match &mut pool.service {
            Some(service) => {
                service.keep_reads(crate::shared::kept);
                service.handle_tree(id, op, payload, out, file_time_ns())
            }
            None => failure(out, protocol::ERR_INTERNAL),
        })
    }

    /// `TREE_COUNTS`.
    fn lend_counts(
        id: usize,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<(u32, usize, Option<OwnedHandle>), Error> {
        let lent = with_pool(|pool| {
            let service = pool.service.as_mut().ok_or(protocol::ERR_INTERNAL)?;
            let counts = service.lend_counts(id, payload, crate::shared::counts)?;
            // Only a full table of capabilities refuses.
            counts.share().map_err(|_| protocol::ERR_GRANTS_FULL)
        })?;
        Ok(match lent {
            Ok(object) => (TREE_COUNTS, 0, Some(object)),
            Err(code) => {
                let (op, len) = failure(out, code);
                (op, len, None)
            }
        })
    }

    /// `TREE_MAP`.
    fn map_part(
        id: usize,
        payload: &[u8],
        out: &mut [u8],
    ) -> Result<(u32, usize, Option<OwnedHandle>), Error> {
        let shared = with_pool(|pool| {
            let service = pool.service.as_mut().ok_or(protocol::ERR_INTERNAL)?;
            let (pages, writable) = service.map_part(id, payload, crate::shared::part)?;
            // Only a full table of capabilities refuses.
            pages.share(writable).map_err(|_| protocol::ERR_GRANTS_FULL)
        })?;
        Ok(match shared {
            Ok(object) => (TREE_MAP, 0, Some(object)),
            Err(code) => {
                let (op, len) = failure(out, code);
                (op, len, None)
            }
        })
    }

    /// `TREE_PAGES`.
    fn lend_part(
        id: usize,
        payload: &[u8],
        out: &mut [u8],
        buffers: &mut Buffers,
    ) -> Result<(u32, usize, Option<OwnedHandle>), Error> {
        let lent = with_pool(|pool| {
            let service = pool.service.as_mut().ok_or(protocol::ERR_INTERNAL)?;
            let (pages, len) = service.keep_part(id, payload, crate::shared::kept)?;
            Ok((pages.lend(), len))
        })?;
        let given = lent.and_then(|(object, len)| {
            // Only without memory, and the client can read the file.
            let given = object.and_then(|object| buffers.lend(object));
            Ok((given.map_err(|_| protocol::ERR_GRANTS_FULL)?, len))
        });
        Ok(match (given, out.first_chunk_mut()) {
            (Ok((object, len)), Some(count)) => {
                *count = len.to_le_bytes();
                (TREE_PAGES, 4, Some(object))
            }
            (given, _) => {
                let (op, len) = failure(out, given.err().unwrap_or(protocol::ERR_INTERNAL));
                (op, len, None)
            }
        })
    }

    /// `TREE_READ_SHARED`: read piece by piece, so that others can use the pool in between.
    fn read_shared(
        id: usize,
        payload: &[u8],
        out: &mut [u8],
        buffers: &mut Buffers,
    ) -> Result<(u32, usize, Option<OwnedHandle>), Error> {
        const PIECE: usize = 1 << CHUNK_LOG2;
        let refuse = |out: &mut [u8], code| {
            let (op, len) = failure(out, code);
            Ok((op, len, None))
        };
        let (Some(node), Some(offset), Some(len), 20) = (
            u64_at(payload, 0),
            u64_at(payload, 8),
            u32_at(payload, 16),
            payload.len(),
        ) else {
            return refuse(out, ERR_MALFORMED);
        };
        // The client can still read without.
        let Ok(buffer) = buffers.take() else {
            return refuse(out, protocol::ERR_GRANTS_FULL);
        };
        let len = (len as usize).min(SHARED_BYTES);
        let mut piece = alloc::vec![0; PIECE];
        let mut done = 0;
        while done < len {
            let wanted = (len - done).min(PIECE);
            let mut request = [0; 20];
            request[..8].copy_from_slice(&node.to_le_bytes());
            request[8..16].copy_from_slice(&offset.saturating_add(done as u64).to_le_bytes());
            request[16..].copy_from_slice(&(wanted as u32).to_le_bytes());
            let (op, n) = tree_request(id, TREE_READ, &request, &mut piece[..wanted])?;
            if op != TREE_READ {
                if done > 0 {
                    break;
                }
                let code = piece.first_chunk().map_or(0, |c| u32::from_le_bytes(*c));
                return refuse(out, code);
            }
            buffer.write(done, &piece[..n]);
            done += n;
            if n < wanted {
                break;
            }
        }
        let Ok(memory) = buffer.finish(done) else {
            return refuse(out, protocol::ERR_GRANTS_FULL);
        };
        // Asked after the last piece was read. If a program begins to change the file later, the counts say so.
        let can_be_kept = with_pool(|pool| {
            let service = pool.service.as_ref();
            service.is_some_and(|service| service.can_be_kept(node))
        })?;
        let Some(answer) = out.first_chunk_mut::<5>() else {
            return refuse(out, protocol::ERR_INTERNAL);
        };
        answer[..4].copy_from_slice(&(done as u32).to_le_bytes());
        answer[4] = can_be_kept.into();
        Ok((TREE_READ_SHARED, answer.len(), Some(memory)))
    }

    /// `TREE_WRITE_SHARED`: written piece by piece, as it is read.
    fn write_shared(
        id: usize,
        payload: &[u8],
        memory: Option<&OwnedHandle>,
        out: &mut [u8],
        buffers: &mut Buffers,
    ) -> Result<(u32, usize), Error> {
        let (Some(node), Some(offset), Some(len), Some(memory), 20) = (
            u64_at(payload, 0),
            u64_at(payload, 8),
            u32_at(payload, 16),
            memory,
            payload.len(),
        ) else {
            return Ok(failure(out, ERR_MALFORMED));
        };
        let Ok(bytes) = buffers.read_client(memory, len as usize) else {
            return Ok(failure(out, ERR_MALFORMED));
        };
        // Others can use the pool between two pieces.
        let write = |request: &[u8], out: &mut [u8]| tree_request(id, TREE_WRITE, request, out);
        crate::service::trees::write_pieces(node, offset, &bytes, out, write)
    }

    /// Remove the grant `badge` whose capability never reached anyone.
    fn forget_grant(badge: u64) -> Result<(), Error> {
        with_pool(|pool| {
            if let Some(service) = &mut pool.service {
                service.grants().remove(badge);
            }
        })
    }

    /// Answer `POOL_STATE` and `UNLOCK` on the `tfs-unlock` endpoint. The request buffer,
    /// which held the secret, is wiped after every request.
    fn serve_unlock(endpoint: Endpoint) -> Result<(), Error> {
        let mut request = zeroize::Zeroizing::new([0u8; MAX_MESSAGE]);
        let mut reply = [0; MAX_MESSAGE];
        loop {
            let mut message = Message::new(&mut request[..])?;
            let mut token = endpoint.recv(&mut message, Deadline::Never)?;
            let mut has_caps = false;
            for handle in message.caps() {
                has_caps = true;
                let _ = handle.close();
            }
            let capacity = token.capacity().max(HEADER_SIZE);
            let out = &mut reply[HEADER_SIZE..capacity];
            let (op, len) = match protocol::decode(message.bytes()) {
                Ok(p) if !has_caps => unlock_request(p.op, p.payload, out)?,
                _ => failure(out, ERR_MALFORMED),
            };
            zeroize::Zeroize::zeroize(&mut request[..]);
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

    fn unlock_request(op: u32, payload: &[u8], out: &mut [u8]) -> Result<(u32, usize), Error> {
        let budget = ARGON2_KIB.load(Ordering::Acquire);
        match op {
            protocol::POOL_STATE if payload.is_empty() && out.len() >= 5 => {
                out[0] = with_pool(|pool| state(pool))?;
                out[1..5].copy_from_slice(&budget.to_le_bytes());
                Ok((protocol::POOL_STATE, 5))
            }
            protocol::UNLOCK => {
                let secret = match parse_unlock(payload) {
                    Ok(secret) => secret,
                    Err(code) => return Ok(failure(out, code)),
                };
                let block = Handle::from_raw(BLOCK.load(Ordering::Acquire));
                let result = with_pool(|pool| {
                    let Some(device) = pool.locked.take() else {
                        return Err(protocol::ERR_NOT_LOCKED);
                    };
                    let now = file_time_ns();
                    let limits = unlock_limits(budget);
                    match Service::unlock(device, secret, limits, Box::new(KernelEntropy), now) {
                        Ok(mut service) => {
                            set_up(&mut service);
                            if HAS_WORKED.load(Ordering::Acquire) {
                                service.system_works(SECURITY);
                            }
                            pool.service = Some(service);
                            let _ = debug_write("tfs-server: encrypted pool unlocked\n");
                            if let Ok(block) = block {
                                crate::block::mounted(block);
                            }
                            Ok(())
                        }
                        Err((e, device)) => {
                            if device.is_none() {
                                let _ = debug_write(
                                    "tfs-server: WARNING the unlocked pool could not be mounted; \
                                     it is left untouched\n",
                                );
                            }
                            pool.locked = device;
                            Err(unlock_code(e))
                        }
                    }
                })?;
                Ok(match result {
                    Ok(()) => (protocol::UNLOCK, 0),
                    Err(code) => failure(out, code),
                })
            }
            protocol::SYSTEM_ASKED if payload.is_empty() && out.len() >= 4 => {
                let answer = with_pool(|pool| {
                    let service = pool.service.as_mut();
                    service.map_or([0; 4], |service| {
                        let (asked, needs) = service.unlock_asked();
                        [
                            asked.into(),
                            needs,
                            service.any_unlocked().into(),
                            service.changes_skipped().into(),
                        ]
                    })
                })?;
                out[..4].copy_from_slice(&answer);
                Ok((protocol::SYSTEM_ASKED, 4))
            }
            protocol::SYSTEM_RAN if payload.is_empty() => {
                with_pool(|pool| {
                    if let Some(service) = &mut pool.service {
                        service.desktop_ran();
                    }
                })?;
                Ok((protocol::SYSTEM_RAN, 0))
            }
            protocol::SYSTEM_UNLOCK | protocol::SYSTEM_CHECK => {
                let opens = op == protocol::SYSTEM_UNLOCK;
                let result = unlock_system(payload, unlock_limits(budget), opens)?;
                Ok(match result {
                    Ok(()) => (op, 0),
                    Err(code) => failure(out, code),
                })
            }
            _ => Ok(failure(out, ERR_MALFORMED)),
        }
    }

    /// `SYSTEM_UNLOCK`, or without `opens` `SYSTEM_CHECK`. The pool is free for others while what was typed is checked.
    fn unlock_system(
        typed: &[u8],
        limits: tfs::keys::UnlockLimits,
        opens: bool,
    ) -> Result<Result<(), u32>, Error> {
        if typed.len() > protocol::MAX_PASSWORD {
            return Ok(Err(ERR_MALFORMED));
        }
        let begun = with_pool(|pool| match &mut pool.service {
            Some(service) if opens => service.unlock_begin(),
            Some(service) => service.check_begin(),
            None => Err(protocol::ERR_LOCKED),
        })?;
        let attempt = match begun {
            Ok(attempt) => attempt,
            Err(code) => return Ok(Err(code)),
        };
        let result = attempt.try_typed(typed, limits);
        let done = with_pool(|pool| match &mut pool.service {
            Some(service) => service.unlock_end(&attempt, result),
            None => Err(protocol::ERR_INTERNAL),
        })?;
        let _ = debug_write(match done {
            _ if !opens => return Ok(done),
            Ok(()) => "tfs-server: the user unlocked the system for changes\n",
            Err(_) => "tfs-server: the system stays locked for changes\n",
        });
        Ok(done)
    }

    /// A `FAILURE` reply with `code`.
    fn failure(out: &mut [u8], code: u32) -> (u32, usize) {
        if out.len() < 4 {
            return (FAILURE, 0);
        }
        out[..4].copy_from_slice(&code.to_le_bytes());
        (FAILURE, 4)
    }

    /// What [`open_pool`] found.
    enum Opened {
        Service(Box<Service<Device>>),
        /// An encrypted pool on the disk, waiting for `UNLOCK`.
        Locked(Device),
    }

    /// The pool's device: one type for both, so TFS is compiled once.
    enum Device {
        Ram(MemDevice),
        Disk(Box<ReadsAhead<WritesTogether<Behind<TwoHands>>>>),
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
        fn start_flush(&mut self) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.start_flush(),
                Device::Disk(d) => d.start_flush(),
            }
        }
        fn flush_is_done(&mut self) -> bool {
            match self {
                Device::Ram(d) => d.flush_is_done(),
                Device::Disk(d) => d.flush_is_done(),
            }
        }
        fn finish_flush(&mut self) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.finish_flush(),
                Device::Disk(d) => d.finish_flush(),
            }
        }
        fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.discard(block, count),
                Device::Disk(d) => d.discard(block, count),
            }
        }
    }

    fn on_disk(disk: BlockClient) -> Device {
        let most = disk.most();
        let together = if disk.read_only() { 0 } else { most };
        let (base, entry) = (
            libtoren::window(HAND_STACK_BASE),
            hand_start as *const () as u64,
        );
        // SAFETY: the range is reserved for this stack, and `hand::start` makes the thread once.
        let hand = || unsafe { start_small_thread(base, HAND_STACK_SIZE, entry) };
        let behind = if disk.half() > 0 && hand::start(hand) {
            most
        } else {
            0
        };
        let disk = WritesTogether::new(Behind::new(TwoHands(disk), behind), together);
        Device::Disk(Box::new(ReadsAhead::new(disk, most)))
    }

    /// The pool on the disk behind `block`, or `None` (with a console line saying why) when
    /// there is no disk or it may not or cannot be used.
    fn open_disk(block: Handle) -> Option<Opened> {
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
        let now = file_time_ns();
        let disk_is_test = disk.auto_format();
        let kind = match classify(&mut disk) {
            Ok(kind) => kind,
            Err(_) => {
                say("tfs-server: WARNING disk read failed\n");
                return None;
            }
        };
        match kind {
            DiskKind::Tfs if sealed(&mut disk) => {
                say("tfs-server: the TFS pool on the disk is encrypted: locked until unlocked\n");
                Some(Opened::Locked(on_disk(disk)))
            }
            DiskKind::Tfs => match Service::mount(on_disk(disk), now) {
                Ok(mut service) => {
                    service.set_on_disk();
                    say("tfs-server: mounted TFS volume 'home' from disk\n");
                    crate::block::mounted(block);
                    if !disk_is_test {
                        // An unencrypted pool on a real disk: chosen at install (option 2,
                        // docs/INSTALLER.md) or a test install from 0.5.
                        say(
                            "tfs-server: WARNING this disk is NOT encrypted: anyone with the \
                             disk can read it\n",
                        );
                    }
                    Some(Opened::Service(Box::new(service)))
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
                let seed = seed()?;
                match Service::create(on_disk(disk), seed, now) {
                    Ok(mut service) => {
                        service.set_on_disk();
                        say("tfs-server: TFS volume 'home' created on disk\n");
                        Some(Opened::Service(Box::new(service)))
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

    fn open_pool(block: Option<Handle>) -> Option<Opened> {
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
            seed()?,
            file_time_ns(),
        )
        .ok()
        .map(|service| Opened::Service(Box::new(service)))
    }

    /// The pool and volume UUIDs and the directory-hash salt, from the kernel's random
    /// generator (ABI 0.25, TFS-026). A generator seeded by jitter alone is accepted here, with
    /// a warning: none of these values is key material. Sealed pools will need `Hardware`.
    fn seed() -> Option<[u8; 32]> {
        let mut out = [0; 32];
        match random_fill(&mut out) {
            Ok(RandomQuality::Hardware) => Some(out),
            Ok(RandomQuality::JitterOnly) => {
                let _ = debug_write(
                    "tfs-server: WARNING no hardware random source: IDs and salt from timing jitter only\n",
                );
                Some(out)
            }
            Err(_) => {
                let _ = debug_write(
                    "tfs-server: WARNING the kernel gave no random bytes: not creating a pool or volume\n",
                );
                None
            }
        }
    }

    /// `DISKS`: the driver's `DESCRIBE` reply for `lsblk`.
    fn disks(block: Option<Handle>, payload: &[u8], out: &mut [u8]) -> (u32, usize) {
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

    fn opens_tree(op: u32) -> bool {
        matches!(
            op,
            protocol::TREE
                | protocol::TREE_TO_READ
                | protocol::TREE_FOR_APP
                | protocol::TREE_OF_HOME
        )
    }

    /// Answer requests on `endpoint` with the rights of `access`, one at a time, each under
    /// the pool's lock.
    fn serve(endpoint: Endpoint, access: Access, block: Option<Handle>) -> Result<(), Error> {
        let now = file_time_ns;
        // The pool is set up before the first request is received, so the lines above come
        // before any client's output. Silent from here on: a line could land inside a captured
        // `ls --json`.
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
            let access = access.of(token.badge()?);
            let capacity = token.capacity().max(HEADER_SIZE);
            let out = &mut reply[HEADER_SIZE..capacity];
            let mut tree = None;
            let (op, len) = match protocol::decode(message.bytes()) {
                Ok(p) if !has_caps && opens_tree(p.op) => {
                    match access::check_open_tree(access, p.op, p.payload) {
                        Ok(()) => match open_tree(p.op, p.payload, out) {
                            Ok((len, Some(sender))) => {
                                tree = Some(sender);
                                (p.op, len)
                            }
                            Ok((len, None)) => (FAILURE, len),
                            Err(_) => failure(out, protocol::ERR_INTERNAL),
                        },
                        Err(code) => failure(out, code),
                    }
                }
                Ok(p) if !has_caps && p.op == protocol::OPEN_HOME => {
                    let done = access::check_open_tree(access, p.op, &[]).and_then(|()| {
                        with_pool(|pool| {
                            let service = pool.service.as_mut();
                            service
                                .ok_or(protocol::ERR_INTERNAL)?
                                .set_home_open(p.payload)
                        })
                        .map_err(|_| protocol::ERR_INTERNAL)?
                    });
                    match done {
                        Ok(()) => (p.op, 0),
                        Err(code) => failure(out, code),
                    }
                }
                Ok(p) if !has_caps && p.op == protocol::DISKS => {
                    match access::check(access, p.op, &[]) {
                        Ok(()) => disks(block, p.payload, out),
                        Err(code) => failure(out, code),
                    }
                }
                Ok(p) if !has_caps => with_pool(|pool| match &mut pool.service {
                    Some(service) => service.handle(access, p.op, p.payload, out, now()),
                    None if pool.locked.is_some() => failure(out, protocol::ERR_LOCKED),
                    None => failure(out, protocol::ERR_INTERNAL),
                })?,
                _ => failure(out, ERR_MALFORMED),
            };
            let mut answer = Message::new(&mut reply)?;
            if HEADER_SIZE + len <= token.capacity() {
                let size = protocol::encode(answer.buffer_mut(), op, len)
                    .map_err(|_| Error::InvalidArgument)?;
                answer.set_len(size)?;
            }
            // If the caller does not get it, it closes here, and with it the tree.
            if let Some(sender) = &tree {
                answer.push_cap(sender.handle())?;
            }
            match token.reply(answer) {
                Ok(()) | Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
    }
}
