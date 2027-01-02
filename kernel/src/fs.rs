//! The file service (roadmap 0.5).
//!
//! TFS does not run in the kernel: linked in, it would add about 390 KiB of code
//! (measured 2026-12-15) and a whole file system to ring 0. The boot module
//! `tfs-server` owns the volume and serves it over an endpoint. The kernel
//! only holds a send capability to that endpoint. If there is a virtio-blk
//! disk (else an AHCI controller with an ATA disk), the kernel starts
//! `virtio-blk-driver` (`ahci-driver`) on it and connects the two
//! with a second endpoint (`block`, docs/STORAGE_DRIVERS.md): the server then
//! decides whether it may use the disk, and otherwise keeps the volume in RAM. The shell's file commands start the small `tfs-client`
//! module with the command as its arguments and a send capability derived
//! from the kernel's; the client prints the result itself. A shell in user
//! mode will later call the server directly, with no kernel part.
//!
//! The server has a second endpoint, `tfs-settings`, whose calls reach only
//! the settings directories; ordinary clients' calls never do (ADR-0028).
//! Only `settings-server` gets a sender on it (`crate::settings`).

use crate::arch::pci::DiskBus;
use crate::cap::{Endpoint, Object, Table, flags, rights};
use crate::ipc::Notification;
use crate::mm::tryarc::TryArc;
use crate::process::{ExitStatus, Process};
use crate::programs::{BootModuleGrant, Grant, StartError, Target};
use crate::sync::Mutex;
use crate::terminal::Terminal;
use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

/// The boot module that serves the volume.
pub const SERVER: &str = "tfs-server";
/// The boot module that runs one file command.
pub const CLIENT: &str = "tfs-client";
/// The endpoint's name in both startup blocks.
const CAP: &str = "tfs";
/// The second endpoint's name in `tfs-server`'s startup block. Calls on it
/// reach only the settings directories, and calls on `tfs` never do
/// (ADR-0028, user/tfs-server/src/access.rs). Only `settings-server` gets a
/// sender ([`settings_grant`]).
const SETTINGS_CAP: &str = "tfs-settings";
/// The third endpoint: `UNLOCK` and `POOL_STATE` for an encrypted pool,
/// nothing else (user/README.md). Only the boot module `unlock` gets a
/// sender ([`unlock_grant`]).
const UNLOCK_CAP: &str = "tfs-unlock";
/// The fourth endpoint (ADR-0037): for the powerbox, the path ops of `tfs`
/// plus `GRANT`, which answers with a badged sender on this same endpoint
/// that reaches one file or folder. The server gets RECEIVE and SEND,
/// transferable, so the badged senders it mints can be passed on; the
/// powerbox's own sender is not ([`powerbox_grant`]).
const POWERBOX_CAP: &str = "tfs-powerbox";
/// The fifth endpoint (ADR-0048): calls on it reach only the directory for secrets, and calls on
/// the others never do. Only `vm-host` gets a sender ([`secrets_grant`]).
const SECRETS_CAP: &str = "tfs-secrets";
/// The sixth endpoint (ADR-0065): what starting an installed app takes, for the worker that does it
/// from the desktop ([`apps_grant`]).
const APPS_CAP: &str = "tfs-apps";
/// The package service's badge there (`user/tfs-server/src/access.rs`).
const PACKAGES_BADGE: u64 = 1;
/// `updater`'s there: it gets the lowest security version that may be installed, and nothing else.
const UPDATES_BADGE: u64 = 2;
/// `driver-service`'s there: it gets the folder where it keeps the driver packages.
const DRIVERS_BADGE: u64 = 3;
/// That of the program that looks for updates: it keeps its notes there, and gets nothing else.
const NOTES_BADGE: u64 = 4;
/// Its name for that sender.
const LOWEST_CAP: &str = "lowest-security";
const NOTES_CAP: &str = "update-notes";
/// The partition server's block service endpoint (the Toren partition), in its
/// and the file server's startup blocks.
const BLOCK_CAP: &str = "block";
/// The block driver's raw disk endpoint (user/disk-protocol.rs), in the
/// driver's and the partition server's startup blocks. Only the partition
/// server can send on it (DOS-180).
const DISK_CAP: &str = "disk";
/// The boot module between the block driver and the file system servers:
/// it parses the partition table without a DMA grant (DOS-180,
/// docs/STORAGE_DRIVERS.md "Partition layer").
const PART_SERVER: &str = "part-server";
/// The partition server's second, read-only endpoint: the disk's other partitions (FAT,
/// exFAT, ext4, NTFS) for `fsread` (docs/FOREIGN_FS.md). Never given in the install boot.
const FOREIGN_CAP: &str = "block-ro";
/// The partition server's third endpoint: one FAT or exFAT partition at a time, read and
/// write (never the EFI system partition, Toren's, NTFS or ext; docs/STORAGE_DRIVERS.md).
/// Never given in the install boot. No program holds it yet except the test cases' `fsread`.
const FAT_CAP: &str = "block-fat";
/// The partition server's fourth endpoint: the system slot that the running system was not
/// started from (ADR-0058 step 3). Only `updater` gets a sender ([`update`]).
const SLOT_CAP: &str = "block-slot";
/// The partition server's fifth endpoint: some of the settings in `toren/boot.conf` (ADR-0028). Only
/// `settings-server` gets a sender ([`boot_conf_grant`]).
const CONF_CAP: &str = "block-conf";
/// The partition server's sixth endpoint: single partitions of the disk that Toren runs from, for the disk manager's engine
/// (ADR-0078, [`manage_disks`]).
const MANAGE_CAP: &str = "block-manage";
/// The partition server's seventh endpoint: the swap partition (ADR-0039). Only `swap-service` gets a sender ([`start_swap`]).
const SWAP_CAP: &str = "block-swap";
/// The boot module that carries stowed memory between the kernel and that partition.
const SWAP_SERVICE: &str = "swap-service";
/// The boot module that installs an update file (docs/INSTALLER.md, "Update files").
const UPDATER: &str = "updater";
/// The program that reads foreign file systems through it (user/fsread).
pub const FSREAD: &str = "fsread";
/// How long one `fsread` command may take (a copy into TFS commits per piece).
#[cfg(feature = "test-cases")]
const FSREAD_WAIT_MS: u64 = 120_000;
/// The boot module that drives a virtio-blk disk.
const DISK_DRIVER: &str = "virtio-blk-driver";
/// The driver's notification for how many disks it serves, one bit each. Disk `n` is reached through a
/// sender with badge `n` on the driver's endpoint. A driver that does not raise it has one disk.
const DISKS_CAP: &str = "found-disks";
/// The most that a driver serves (`DISKS_MAX` in user/disk-serve.rs).
const DRIVER_DISKS_MAX: usize = 8;
/// The partition server's notification for what it found on its disk, in every boot but the installer's.
const FOUND_CAP: &str = "found";
/// The bits in it (user/block-serve.rs), besides one that says that it has looked: there is a place for the
/// user's files; this system was started from a partition of the disk.
const FOUND_FILES: u64 = 2;
const FOUND_START: u64 = 4;
/// How long it may take to look.
const FOUND_WAIT_MS: u64 = 20_000;
/// The boot module that drives an AHCI (SATA) controller's disks.
const AHCI_DRIVER: &str = "ahci-driver";
/// The boot module that drives an NVMe controller's first namespace, read-only
/// (docs/STORAGE_DRIVERS.md "NVMe driver plan").
const NVME_DRIVER: &str = "nvme-driver";
/// The boot module that drives a memory card in an SD host controller.
const SD_DRIVER: &str = "sdhci-driver";
/// All but the first exit with this code when their controller has no disk (no ATA
/// disk, no active namespace, no card).
const AHCI_NO_DISK: u32 = 4;
/// ... and with this one after `list` (the hardware test) named every disk they found.
const DISKS_LISTED: u32 = 5;
/// How long one of these drivers may take to bring up its ports or
/// controller (link detection, disk spin-up, `CAP.TO`) before it serves.
const AHCI_READY_MS: u64 = 30_000;
/// How long a file command may take.
#[cfg(feature = "test-cases")]
const CLIENT_WAIT_MS: u64 = 10_000;
/// The boot module that installs Toren OS on the disk (docs/INSTALLER.md).
const INSTALLER: &str = "installer";
/// The program that changes the disks' partitions while Toren runs (ADR-0078).
const DISK_MANAGER: &str = "disk-manager";
/// The apps that the installer puts on the disk (tools/app-bundle), if the image has them.
const LINUX_APPS: &str = "linux-apps.bundle";
/// The system that the installer writes on a disk (`make esp-image`).
const SYSTEM_IMAGE: &str = "system.image";
/// The largest that either may be.
const INSTALLED_MAX: usize = 1 << 30;
/// How long an install may take (format and checks of a large disk).
const INSTALL_WAIT_MS: u64 = 60 * 60 * 1000;

/// Booted from the "Install Toren OS" entry (`install` on the command line,
/// read before the bootloader's memory is reclaimed), or from "Update Toren OS"
/// (`update`, which sets [`UPDATE_BOOT`] too). Only then does `installer` get
/// the partition server's endpoint and the disk driver run in install mode.
/// In any other boot no process can write outside the Toren partition (and
/// FAT data partitions, [`FAT_CAP`]), except `updater` in the system slot that
/// is not running ([`SLOT_CAP`]), and the partition server itself, which
/// changes the start menu's one sector for it and when a new version has
/// worked ([`system_works`]). The disk manager changes other partitions, while its window is open, and with the table keys
/// ([`manage_disks`]).
static INSTALL_BOOT: AtomicBool = AtomicBool::new(false);
/// The installer's boot is an update (ADR-0058): the partition server lets the
/// installer write only the system partitions of a disk the installer made, and
/// changes the partition table only to convert the old layout.
static UPDATE_BOOT: AtomicBool = AtomicBool::new(false);
/// The partition servers' endpoints in the installer's boot, one for each disk, kept for `installer`.
static INSTALL_DISKS: Mutex<Vec<TryArc<Endpoint>>> = Mutex::new(Vec::new());
/// Their names in its startup block.
const INSTALL_CAPS: [&str; 16] = [
    BLOCK_CAP, "block2", "block3", "block4", "block5", "block6", "block7", "block8",
    "block9", "block10", "block11", "block12", "block13", "block14", "block15", "block16",
];

/// The partition server's read-only endpoint and the kernel's sender on it (`foreign_grant`).
struct ForeignDisk {
    endpoint: TryArc<Endpoint>,
    holder: &'static Table,
    send: u32,
}

/// The partition server's notification for [`system_works`], in its startup block.
const BOOT_CAP: &str = "boot";
/// The bit that says so (`BOOT_WORKS` in user/block-serve.rs).
const BOOT_WORKS: u64 = 1 << 8;
/// That notification, until it has been raised.
static WORKS: Mutex<Option<TryArc<Notification>>> = Mutex::new(None);
/// The file service's, in its startup block. It keeps the security version of a system that works (ADR-0058).
const WORKS_CAP: &str = "works";
/// The bit that says so (`WORKS` in user/tfs-server/src/main.rs).
const FILES_WORK: u64 = 1 << 63;
static FILES: Mutex<Option<TryArc<Notification>>> = Mutex::new(None);

/// The shell or desktop has run for a while (`user_shell`): tell the partition
/// server. If this is a new version on trial, and its disk is mounted, the
/// server makes it the one the start menu starts (ADR-0058, step 2). The file service hears it too, if the system was
/// started from an installed disk: a stick that somebody tries says nothing about what that disk may get.
pub fn system_works() {
    if let Some(works) = WORKS.lock().take() {
        works.raise(BOOT_WORKS);
        if let Some(files) = FILES.lock().take() {
            files.raise(FILES_WORK);
        }
    }
}

static FOREIGN: Mutex<Option<ForeignDisk>> = Mutex::new(None);
/// The partition server's FAT/exFAT write endpoint and the kernel's sender on it (`fat_grant`).
static FAT: Mutex<Option<ForeignDisk>> = Mutex::new(None);
/// Its endpoint for the system slot that is not running ([`update`]).
static SLOT: Mutex<Option<ForeignDisk>> = Mutex::new(None);
/// Its endpoint for `toren/boot.conf` ([`boot_conf_grant`]).
static CONF: Mutex<Option<ForeignDisk>> = Mutex::new(None);
/// Its endpoint for the disk manager.
static MANAGE: Mutex<Option<ForeignDisk>> = Mutex::new(None);
/// The same for its swap partition.
static SWAP: Mutex<Option<ForeignDisk>> = Mutex::new(None);

/// A new read-only endpoint for the partition server, with the kernel's sender (SEND to call, GRANT
/// to pass the window; transferable, so the user shell can hand it to `fsread`). `None` in the
/// install boot, where the installer is the disk's only client.
fn foreign_endpoint() -> Option<(TryArc<Endpoint>, Table, u32)> {
    if install_boot() {
        return None;
    }
    let endpoint = Endpoint::create()?;
    let holder = Table::with_owner(0).ok()?;
    let send = holder
        .insert_root(Object::Endpoint(endpoint.clone()), rights::SEND | rights::GRANT, flags::TRANSFERABLE)
        .ok()?;
    Some((endpoint, holder, send))
}

/// The partition server given `endpoint` serves the disk: keep it for `foreign_grant` or
/// `fat_grant`.
fn publish_foreign(to: &Mutex<Option<ForeignDisk>>, endpoint: Option<(TryArc<Endpoint>, Table, u32)>) {
    if let Some((endpoint, holder, send)) = endpoint {
        // Lives as long as the kernel, like the file service's holder.
        let holder = Box::leak(Box::new(holder));
        *to.lock() = Some(ForeignDisk { endpoint, holder, send });
    }
}

/// Start block driver `driver` on `address` serving `endpoint` (`disk`, RECEIVE); it raises in `found-disks` which it has.
fn start_block_driver(
    driver: &'static crate::limine::Module, address: (u16, u8, u8, u8), endpoint: &TryArc<Endpoint>,
    disks: &TryArc<Notification>,
) -> Result<Arc<Process>, StartError> {
    let serve = Grant { name: DISK_CAP, object: Object::Endpoint(endpoint.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let disks = Grant { name: DISKS_CAP, object: Object::Notification(disks.clone()), rights: rights::SEND, under: None, flags: 0 };
    crate::programs::start_pci_service(driver, address, driver_mode(), &[serve, disks])
}

/// A driver that ended (no disk, a failure) gives its controller back in its
/// last thread, and a worker may still reset it after that; both use the
/// kernel's PCI register window, so the next controller's assignment waits
/// until they are done (DOS-201). Not a timing guess: this waits for the
/// retirement itself, bounded only in case the hardware hangs.
pub(crate) fn wait_retired(process: &Process) {
    let deadline = crate::sched::deadline_after_ms(RETIRE_WAIT_MS);
    while process.threads() != 0 || crate::arch::pci::retirement_pending() {
        if crate::time::ticks() >= deadline {
            crate::println!("Disk: warning: the previous controller is still being reset");
            return;
        }
        crate::sched::sleep_ms(1);
    }
}

/// Upper bound for `wait_retired`: an NVMe shutdown may take 10 s, and a
/// retirement worker waits for pending PCIe transactions.
pub(crate) const RETIRE_WAIT_MS: u64 = 30_000;

/// The way to the disks of one driver. When nobody has it, and their partition servers are gone, the driver ends.
struct Controller {
    /// `None` for a USB disk.
    address: Option<(u16, u8, u8, u8)>,
    endpoint: TryArc<Endpoint>,
    /// Holds `found-disks`.
    holder: Table,
    /// For each disk a sender, for its partition server, and one with the table key ([`TABLE_KEY`]) for the disk manager.
    disks: [(u32, u32); DRIVER_DISKS_MAX],
    count: usize,
    /// The driver, unless it does more than disks.
    driver: Option<Arc<Process>>,
}

/// A badge with this bit may write the partition table (user/disk-protocol.rs).
const TABLE_KEY: u64 = 1 << 8;

impl Controller {
    /// The two senders for the disk with this number, from 1. `root` can make them, and has to be closed afterwards.
    fn senders(holder: &Table, root: u32, number: u64) -> Option<(u32, u32)> {
        let sender = holder.mint_badge(root, rights::SEND | rights::GRANT, 0, number).ok()?;
        let key = holder.mint_badge(root, rights::SEND, flags::TRANSFERABLE, number | TABLE_KEY).ok()?;
        Some((sender, key))
    }

    /// What `senders` needs. As long as it is there, nobody can see that the driver has gone.
    fn root(holder: &Table, endpoint: &TryArc<Endpoint>) -> Option<u32> {
        holder.insert_root(Object::Endpoint(endpoint.clone()), rights::SEND | rights::GRANT | rights::RECEIVE, flags::TRANSFERABLE).ok()
    }

    fn key(&self, disk: usize, name: &'static str) -> Grant<'_> {
        Grant { name, object: Object::Endpoint(self.endpoint.clone()), rights: rights::SEND, under: Some((&self.holder, self.disks[disk].1)), flags: flags::TRANSFERABLE }
    }
}

/// The disk that Toren uses: its controller, and which of the disks there.
static OWN: Mutex<Option<(Arc<Controller>, usize)>> = Mutex::new(None);

/// A disk with its partition server. Whoever drops it lets go of the disk: then nobody can reach the server or
/// the driver any more, and they end.
struct Served {
    block: TryArc<Endpoint>,
    /// Holds a sender on `block`, so the server never sees "no sender" before the file service exists.
    holder: Table,
    foreign: Option<(TryArc<Endpoint>, Table, u32)>,
    fat: Option<(TryArc<Endpoint>, Table, u32)>,
    slot: Option<(TryArc<Endpoint>, Table, u32)>,
    conf: Option<(TryArc<Endpoint>, Table, u32)>,
    manage: Option<(TryArc<Endpoint>, Table, u32)>,
    swap: Option<(TryArc<Endpoint>, Table, u32)>,
    works: Option<TryArc<Notification>>,
    /// `FOUND_*`.
    found: u64,
    /// Its controller, and which of the disks there.
    way: (Arc<Controller>, usize),
}

impl Served {
    /// This is the disk that the running system uses.
    fn publish(self) -> (TryArc<Endpoint>, Table) {
        publish_foreign(&FOREIGN, self.foreign);
        publish_foreign(&FAT, self.fat);
        publish_foreign(&SLOT, self.slot);
        publish_foreign(&CONF, self.conf);
        publish_foreign(&MANAGE, self.manage);
        publish_foreign(&SWAP, self.swap);
        *OWN.lock() = Some(self.way);
        *WORKS.lock() = self.works;
        (self.block, self.holder)
    }
}

/// Start the partition server for disk `at` of a controller: SEND and GRANT on `disk` (to pass its clients' windows on),
/// RECEIVE on a new `block` endpoint and, outside the install boot, on new `block-ro`, `block-fat` and `block-manage`
/// endpoints, and on those for the system that is not running. `managed`: the disk manager looks at it, and nobody else.
#[inline(never)] // what it holds must not be in the frame below a driver's start (`start_controllers`)
fn start_partition_server(controller: &Arc<Controller>, at: usize, managed: bool) -> Option<Served> {
    let Ok(server) = module(PART_SERVER) else {
        crate::println!("Disk: {PART_SERVER} module missing, files stay in RAM");
        return None;
    };
    let block = Endpoint::create()?;
    let holder = Table::with_owner(0).ok()?;
    holder.insert_root(Object::Endpoint(block.clone()), rights::SEND, 0).ok()?;
    let receive = |name, endpoint: &TryArc<Endpoint>| {
        Grant { name, object: Object::Endpoint(endpoint.clone()), rights: rights::RECEIVE, under: None, flags: 0 }
    };
    let mut grants = Vec::new();
    grants.try_reserve_exact(10).ok()?;
    grants.push(Grant {
        name: DISK_CAP,
        object: Object::Endpoint(controller.endpoint.clone()),
        rights: rights::SEND | rights::GRANT,
        under: Some((&controller.holder, controller.disks[at].0)),
        flags: 0,
    });
    grants.push(receive(BLOCK_CAP, &block));
    let mut served = Served { block, holder, foreign: None, fat: None, slot: None, conf: None, manage: None, swap: None, works: None, found: 0, way: (controller.clone(), at) };
    let mut args = alloc::string::String::from(if managed { "manage" } else { partition_mode() });
    let mut found = None;
    // All or none (the install boot).
    if !managed && let (Some(foreign), Some(fat), Some(manage), Some(swap)) = (foreign_endpoint(), foreign_endpoint(), foreign_endpoint(), foreign_endpoint()) {
        grants.push(receive(FOREIGN_CAP, &foreign.0));
        grants.push(receive(FAT_CAP, &fat.0));
        grants.push(receive(MANAGE_CAP, &manage.0));
        grants.push(receive(SWAP_CAP, &swap.0));
        (served.foreign, served.fat, served.manage, served.swap) = (Some(foreign), Some(fat), Some(manage), Some(swap));
        // Started from a GPT partition: perhaps a new version on trial.
        let slot = crate::limine::boot_partition().and_then(|guid| Some((guid, foreign_endpoint()?, foreign_endpoint()?)));
        if let (Some((guid, slot, conf)), Some(works)) = (slot, Notification::create()) {
            args = alloc::format!("{args} boot={:032x}", u128::from_be_bytes(guid));
            grants.push(receive(SLOT_CAP, &slot.0));
            grants.push(receive(CONF_CAP, &conf.0));
            grants.push(Grant {
                name: BOOT_CAP,
                object: Object::Notification(works.clone()),
                rights: rights::SEND | rights::RECEIVE,
                under: None,
                flags: 0,
            });
            (served.slot, served.conf, served.works) = (Some(slot), Some(conf), Some(works));
        }
        let looked = Notification::create()?;
        grants.push(Grant { name: FOUND_CAP, object: Object::Notification(looked.clone()), rights: rights::SEND, under: None, flags: 0 });
        found = Some(looked);
    }
    let process = match crate::programs::start_module(server, &args, &grants) {
        Ok(process) => process,
        Err(e) => {
            crate::println!("Disk: {PART_SERVER} not started: {e:?}");
            return None;
        }
    };
    if let Some(found) = found {
        let deadline = crate::sched::deadline_after_ms(FOUND_WAIT_MS);
        while served.found == 0 && process.status().is_none() && crate::time::ticks() < deadline {
            served.found = found.take_bits();
            if served.found == 0 {
                crate::sched::sleep_ms(1);
            }
        }
        if served.found == 0 {
            crate::println!("Disk: {PART_SERVER} does not say what is on the disk: it is not used");
            return None;
        }
    }
    Some(served)
}

/// The installer's boot: to install, or with `update` to update an installed disk.
pub fn set_install_boot(update: bool) {
    UPDATE_BOOT.store(update, Ordering::Relaxed);
    INSTALL_BOOT.store(true, Ordering::Relaxed);
}

/// The boot without the user's own changes to the system (ADR-0064 section 5). They stay on the disk.
static ORIGINAL_BOOT: AtomicBool = AtomicBool::new(false);

/// Set before [`start`].
pub fn set_original_boot() {
    ORIGINAL_BOOT.store(true, Ordering::Relaxed);
}

/// The hardware test boot (`test=hwtest`): the disk drivers serve every disk read-only, so
/// nothing in this boot can write to a disk (docs/HWTEST.md). Set before [`start`].
static READ_ONLY_BOOT: AtomicBool = AtomicBool::new(false);

#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn set_read_only_boot() {
    READ_ONLY_BOOT.store(true, Ordering::Relaxed);
}

/// The installer's boot, to install or to update: it is the disk's only client.
pub fn install_boot() -> bool {
    INSTALL_BOOT.load(Ordering::Relaxed)
}

pub fn update_boot() -> bool {
    UPDATE_BOOT.load(Ordering::Relaxed)
}

/// The boot that installs from a window. The person can join a network there, so it has the network's services.
static WINDOW_BOOT: AtomicBool = AtomicBool::new(false);

pub fn set_window_boot() {
    WINDOW_BOOT.store(true, Ordering::Relaxed);
}

/// The installer's boots with commands: no network and no guest for its drivers.
pub fn offline_boot() -> bool {
    install_boot() && !WINDOW_BOOT.load(Ordering::Relaxed)
}

/// How long `start` waits for the server to set up its pool (mount or
/// format a disk) and wait for requests.
const READY_WAIT_MS: u64 = 20_000;

struct Service {
    endpoint: TryArc<Endpoint>,
    /// Holds the kernel's send capabilities, so the server never sees "no
    /// sender" and clients get theirs derived from them.
    holder: &'static Table,
    send: u32,
    /// The settings endpoint and the kernel's sender on it.
    settings: TryArc<Endpoint>,
    settings_send: u32,
    secrets: TryArc<Endpoint>,
    secrets_send: u32,
    apps: TryArc<Endpoint>,
    apps_send: u32,
    /// The same with [`PACKAGES_BADGE`].
    packages_send: u32,
    /// The same with [`UPDATES_BADGE`].
    updates_send: u32,
    /// ... and with [`NOTES_BADGE`].
    notes_send: u32,
    /// The same with [`DRIVERS_BADGE`].
    #[cfg_attr(not(all(target_arch = "x86_64", feature = "hypervisor")), expect(dead_code, reason = "there are no guests to fetch"))]
    drivers_send: u32,
    /// The unlock endpoint and the kernel's sender on it ([`unlock_grant`]).
    unlock: TryArc<Endpoint>,
    unlock_send: u32,
    /// The powerbox endpoint and the kernel's sender on it ([`powerbox_grant`]).
    powerbox: TryArc<Endpoint>,
    powerbox_send: u32,
    server: Arc<Process>,
}

static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
/// Set while `start` creates the service (it spawns, so not under `SERVICE`).
static STARTING: AtomicBool = AtomicBool::new(false);
/// Set by `stop` (shutdown): the service is never started or reached again.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// How long `stop` waits for the request the server is working on.
const STOP_WAIT_MS: u64 = 10_000;

#[derive(Debug)]
#[allow(dead_code)] // the fields are read through `Debug`
pub enum Error {
    /// The ISO has no `tfs-server` or `tfs-client` module.
    NotInstalled,
    Start(StartError),
    /// The server has ended (its RAM volume is gone with it).
    Stopped(ExitStatus),
    /// Another caller is starting the service right now.
    Busy,
    NoMemory,
    /// The command did not finish within `CLIENT_WAIT_MS`.
    TimedOut,
    /// The computer is shutting down (`stop`).
    ShuttingDown,
}

pub(crate) fn module(name: &str) -> Result<&'static crate::limine::Module, Error> {
    match crate::programs::find_any(name) {
        Some(Target::Module(m)) => Ok(m),
        _ => Err(Error::NotInstalled),
    }
}

/// Start the server unless it already runs. Its volume is created empty
/// apart from `readme.txt` at each start.
pub fn start() -> Result<(), Error> {
    if STOPPED.load(Ordering::Acquire) {
        return Err(Error::ShuttingDown);
    }
    if let Some(s) = SERVICE.lock().as_ref() {
        return s.server.status().map_or(Ok(()), |status| Err(Error::Stopped(status)));
    }
    if STARTING.swap(true, Ordering::Acquire) {
        return Err(Error::Busy);
    }
    let result = find_disk().and_then(create);
    STARTING.store(false, Ordering::Release);
    let service = result?;
    *SERVICE.lock() = Some(service);
    start_swap();
    Ok(())
}

/// Start the program that keeps stowed memory on the disk, if the disk that Toren runs from is inside the computer. It waits until that disk has a
/// swap partition.
#[inline(never)]
fn start_swap() {
    // None in the installer's boots, and a USB disk can be pulled out.
    let guard = SWAP.lock();
    let Some(partition) = guard.as_ref().filter(|_| !usb_disk() && !READ_ONLY_BOOT.load(Ordering::Relaxed)) else { return };
    let Ok(service) = module(SWAP_SERVICE) else { return };
    let (endpoint, holder, send) = (partition.endpoint.clone(), partition.holder, partition.send);
    drop(guard);
    let disk = Grant { name: SWAP_CAP, object: Object::Endpoint(endpoint), rights: rights::SEND | rights::GRANT, under: Some((holder, send)), flags: 0 };
    let swap = Grant { name: "swap", object: Object::Swap, rights: rights::SEND, under: None, flags: 0 };
    if let Err(e) = crate::programs::start_module(service, "", &[disk, swap]) {
        crate::println!("Memory: {SWAP_SERVICE} not started: {e:?}");
    }
}

/// The disk, if any: the file service gets SEND (and GRANT, to pass its data window) on the partition server's endpoint. Until
/// the service exists the holder keeps a sender, so the partition server never sees "no sender" at its first receive.
/// Before [`create`], so that what that one holds is not in the frames below a driver's start.
#[inline(never)]
fn find_disk() -> Result<Option<(TryArc<Endpoint>, Table)>, Error> {
    module(SERVER)?;
    module(CLIENT)?;
    if install_boot() {
        // The installer, not the file service, is the partition servers'
        // client: the service keeps its pool in RAM. The holders stay alive
        // (leaked), so the partition servers never see "no sender".
        let mut disks = start_disks();
        if disks.len() > INSTALL_CAPS.len() {
            crate::println!("Disk: more than {} disks: the last ones are not used", INSTALL_CAPS.len());
            disks.truncate(INSTALL_CAPS.len());
        }
        let mut blocks = INSTALL_DISKS.lock();
        blocks.try_reserve_exact(disks.len()).map_err(|_| Error::NoMemory)?;
        for disk in disks {
            let (block, holder) = disk.publish();
            blocks.push(block);
            core::mem::forget(holder);
        }
        return Ok(None);
    }
    Ok(start_disk())
}

#[inline(never)]
fn create(disk: Option<(TryArc<Endpoint>, Table)>) -> Result<Service, Error> {
    let server = module(SERVER)?;
    let endpoint = Endpoint::create().ok_or(Error::NoMemory)?;
    let holder = Table::with_owner(0).map_err(|_| Error::NoMemory)?;
    // Transferable, so the user shell's copy can be passed on to the
    // `tfs-client` it spawns ([`shell_grant`]); every other copy is not.
    let send = holder.insert_root(Object::Endpoint(endpoint.clone()), rights::SEND, flags::TRANSFERABLE).map_err(|_| Error::NoMemory)?;
    let grant = Grant { name: CAP, object: Object::Endpoint(endpoint.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let settings = Endpoint::create().ok_or(Error::NoMemory)?;
    let settings_send = holder.insert_root(Object::Endpoint(settings.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let settings_grant = Grant { name: SETTINGS_CAP, object: Object::Endpoint(settings.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let secrets = Endpoint::create().ok_or(Error::NoMemory)?;
    let secrets_send = holder.insert_root(Object::Endpoint(secrets.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let secrets_grant = Grant { name: SECRETS_CAP, object: Object::Endpoint(secrets.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let apps = Endpoint::create().ok_or(Error::NoMemory)?;
    let apps_send = holder.insert_root(Object::Endpoint(apps.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    // Only a holder of RECEIVE can make it, and it stays when that one goes.
    let apps_root = holder.insert_root(Object::Endpoint(apps.clone()), rights::SEND | rights::RECEIVE, 0).map_err(|_| Error::NoMemory)?;
    let packages_send = holder.mint_badge(apps_root, rights::SEND, 0, PACKAGES_BADGE).map_err(|_| Error::NoMemory)?;
    let updates_send = holder.mint_badge(apps_root, rights::SEND, 0, UPDATES_BADGE).map_err(|_| Error::NoMemory)?;
    let notes_send = holder.mint_badge(apps_root, rights::SEND, 0, NOTES_BADGE).map_err(|_| Error::NoMemory)?;
    let drivers_send = holder.mint_badge(apps_root, rights::SEND, 0, DRIVERS_BADGE).map_err(|_| Error::NoMemory)?;
    holder.close(apps_root).map_err(|_| Error::NoMemory)?;
    let apps_grant = Grant { name: APPS_CAP, object: Object::Endpoint(apps.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let works = Notification::create().ok_or(Error::NoMemory)?;
    let works_grant = Grant { name: WORKS_CAP, object: Object::Notification(works.clone()), rights: rights::SEND | rights::RECEIVE, under: None, flags: 0 };
    let unlock = Endpoint::create().ok_or(Error::NoMemory)?;
    let unlock_send = holder.insert_root(Object::Endpoint(unlock.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    let unlock_grant = Grant { name: UNLOCK_CAP, object: Object::Endpoint(unlock.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
    let powerbox = Endpoint::create().ok_or(Error::NoMemory)?;
    let powerbox_send = holder.insert_root(Object::Endpoint(powerbox.clone()), rights::SEND, 0).map_err(|_| Error::NoMemory)?;
    // SEND too: a badged child may only have rights its parent has.
    let powerbox_grant = Grant { name: POWERBOX_CAP, object: Object::Endpoint(powerbox.clone()), rights: rights::RECEIVE | rights::SEND, under: None, flags: flags::TRANSFERABLE };
    let budget = argon2_budget_kib(crate::mm::stats().phys_free);
    // The desktop's picture, for the file service to show among the files, read only
    // (user/tfs-server/src/shipped.rs). Without a desktop there is none.
    let wallpaper = BootModuleGrant::find("wallpaper.png", "wallpaper", WALLPAPER_MAX);
    let shown = wallpaper.as_ref().map_or(0, BootModuleGrant::len) as u64;
    let mut args = [0u8; ARGS_MAX];
    let args = server_args(budget, shown, ORIGINAL_BOOT.load(Ordering::Relaxed), &mut args);
    let server = match &disk {
        Some((block, _)) => {
            let to_disk = Grant { name: BLOCK_CAP, object: Object::Endpoint(block.clone()), rights: rights::SEND | rights::GRANT, under: None, flags: 0 };
            crate::programs::start_module_with_boot_modules(server, args, &[grant, settings_grant, secrets_grant, apps_grant, unlock_grant, powerbox_grant, works_grant, to_disk], wallpaper.as_slice())
        }
        None => crate::programs::start_module_with_boot_modules(server, args, &[grant, settings_grant, secrets_grant, apps_grant, unlock_grant, powerbox_grant, works_grant], wallpaper.as_slice()),
    }
    .map_err(Error::Start)?;
    // Argon2id's working memory is mapped only while a password slot is
    // opened, and given back right after (user/tfs-server/src/heap.rs). The
    // allocator maps in 16 MiB steps, so one step more.
    // The pages of files that it lends are beside the limit, but not their page tables, nor what it remembers about them.
    let for_lent = crate::mm::addrspace::tables_to_lend(crate::mm::frame::stats().0);
    server.raise_page_limit(crate::process::TRUSTED_PAGES + budget / 4 + HEAP_STEP_PAGES + shown.div_ceil(4096) + for_lent);
    drop(disk);
    *FILES.lock() = Some(works);
    // Wait until the server receives: its console lines about the disk then
    // come before the boot line, never inside a captured command's output.
    let deadline = crate::sched::deadline_after_ms(READY_WAIT_MS);
    while !endpoint.queue.lock().has_receiver() && server.status().is_none() && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
    // Lives as long as the kernel: the service is never torn down.
    let holder = Box::leak(Box::new(holder));
    Ok(Service { endpoint, holder, send, settings, settings_send, secrets, secrets_send, apps, apps_send, packages_send, updates_send, drivers_send, notes_send, unlock, unlock_send, powerbox, powerbox_send, server })
}

/// What the heap of `tfs-server` maps at a time (user/tfs-server/src/heap.rs).
const HEAP_STEP_PAGES: u64 = 4096;

/// Most Argon2id memory `tfs-server` may use to open a password slot (TFS
/// key slots, docs/TFS.md): half the RAM free when the service starts, at
/// most TFS's default of 1 GiB, in whole MiB. Below TFS's floor of 64 MiB a
/// password slot cannot be opened (the recovery key still can); the server
/// says so. In KiB.
fn argon2_budget_kib(free_bytes: u64) -> u64 {
    const MIB_IN_KIB: u64 = 1024;
    const DEFAULT_KIB: u64 = 1024 * MIB_IN_KIB;
    (free_bytes / 2 / 1024).min(DEFAULT_KIB) / MIB_IN_KIB * MIB_IN_KIB
}

/// The largest wallpaper that is shown as a file: as `programs::wallpaper_grant` takes it.
const WALLPAPER_MAX: usize = 4 << 20;
/// Room for [`server_args`]: at most 52 bytes, as the budget is at most 2^20 and the wallpaper 2^22.
const ARGS_MAX: usize = 56;

/// `tfs-server`'s arguments: `argon2-kib=<budget> wallpaper=<length>`, and ` original=1` to leave the
/// user's changes to the system out.
fn server_args(budget_kib: u64, wallpaper: u64, original: bool, buf: &mut [u8; ARGS_MAX]) -> &str {
    use core::fmt::Write;
    struct Out<'a>(&'a mut [u8; ARGS_MAX], usize);
    impl Write for Out<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let end = self.1 + s.len();
            self.0.get_mut(self.1..end).ok_or(core::fmt::Error)?.copy_from_slice(s.as_bytes());
            self.1 = end;
            Ok(())
        }
    }
    let mut out = Out(buf, 0);
    let len = match write!(out, "argon2-kib={budget_kib} wallpaper={wallpaper}{}", if original { " original=1" } else { "" }) {
        Ok(()) => out.1,
        Err(_) => 0,
    };
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

/// The disk for the user's files, with its partition server's endpoint and a table holding a sender on it.
/// `None` (with the reason on the console) when there is none.
///
/// It is the disk that this system was started from. When that has no disk of its own (a CD, or the stick with
/// the installer) it is the first one with Toren's files, or else the first one, whose other partitions can
/// be read.
fn start_disk() -> Option<(TryArc<Endpoint>, Table)> {
    choose_disk(start_disks())
}

#[inline(never)]
fn choose_disk(mut disks: Vec<Served>) -> Option<(TryArc<Endpoint>, Table)> {
    let best = (0..disks.len()).rev().max_by_key(|&at| disks[at].found)?;
    let chosen = disks.swap_remove(best);
    // Nothing reaches the others any more. Their controllers are reset now, not while another driver starts.
    let unused: Vec<_> = disks.into_iter()
        .filter(|other| !Arc::ptr_eq(&other.way.0, &chosen.way.0))
        .filter_map(|other| other.way.0.driver.clone())
        .collect();
    for driver in unused {
        wait_retired(&driver);
    }
    Some(chosen.publish())
}

/// Whether the disk that [`start_disk`] looks for is the last of `disks`.
fn decided(disks: &[Served]) -> bool {
    let wanted = if crate::limine::boot_partition().is_some() { FOUND_START } else { FOUND_FILES };
    disks.last().is_some_and(|disk| disk.found & wanted != 0)
}

/// Every disk in the computer, for the installer; in any other boot no more than it takes to find the right one.
fn start_disks() -> Vec<Served> {
    let mut disks = Vec::new();
    if usb_disk() {
        disks.extend(start_usb_disk());
        return disks;
    }
    crate::arch::pci::sata_mode_hints();
    if READ_ONLY_BOOT.load(Ordering::Relaxed) {
        list_disks();
    }
    for bus in DISK_BUSES {
        if start_controllers(bus, &mut disks, None).is_none() {
            crate::println!("Disk: no memory to use more disks");
            break;
        }
        if decided(&disks) {
            break;
        }
    }
    disks
}

/// Toren is on a USB disk, or is to be installed on one (docs/INSTALLER.md "On a USB disk"):
/// `disk=usb` on the boot line or in `toren/boot.conf`. Then no driver is started for any other
/// disk, so nothing in this boot can read or write the disks inside the computer.
static USB_DISK: AtomicBool = AtomicBool::new(false);

/// Set before the USB drivers start.
pub fn set_usb_disk() {
    USB_DISK.store(true, Ordering::Relaxed);
}

pub fn usb_disk() -> bool {
    USB_DISK.load(Ordering::Relaxed)
}

/// `disk=stick`: the USB disk to install on is the stick that the computer was started from
/// (docs/INSTALLER.md "On the stick itself"). Everything that is read from it is in memory by then.
static START_STICK: AtomicBool = AtomicBool::new(false);

/// Set before the USB drivers start. It means something only in the boot that installs.
pub fn set_start_stick() {
    set_usb_disk();
    START_STICK.store(true, Ordering::Relaxed);
}

fn start_stick() -> bool {
    START_STICK.load(Ordering::Relaxed) && install_boot() && !update_boot()
}

/// With the senders on it.
type UsbDisk = (TryArc<Endpoint>, Table, (u32, u32));
/// The endpoint each USB driver may serve a disk on, until [`start_usb_disk`] has chosen.
static USB_DISKS: Mutex<Vec<UsbDisk>> = Mutex::new(Vec::new());

/// What the USB driver of a controller gets with `disk=usb`: which disk to look for
/// (user/xhci-driver/src/choose.rs), and the endpoint to serve it on.
pub fn usb_disk_grant(address: (u16, u8, u8, u8)) -> Option<(alloc::string::String, Grant<'static>)> {
    if !usb_disk() || READ_ONLY_BOOT.load(Ordering::Relaxed) {
        return None;
    }
    let guid = |guid: [u8; 16]| u128::from_be_bytes(guid);
    let started = crate::limine::boot_disk();
    let wanted = if start_stick() {
        if started == [0; 16] {
            crate::println!("Disk: the stick cannot be recognized: it has no GUID partition table");
            return None;
        }
        alloc::format!("disk=install is={:032x}", guid(started))
    } else if install_boot() {
        alloc::format!("disk=install not={:032x}", guid(started))
    } else {
        alloc::format!("disk=serve has={:032x}", guid(crate::limine::boot_partition()?))
    };
    let endpoint = Endpoint::create()?;
    let holder = Table::with_owner(0).ok()?;
    let root = Controller::root(&holder, &endpoint)?;
    let senders = Controller::senders(&holder, root, 1)?;
    holder.close(root).ok()?;
    let mut disks = USB_DISKS.lock();
    if disks.try_reserve(1).is_err() {
        crate::println!("Disk: no memory for the USB disks at {:04x}:{:02x}:{:02x}.{}", address.0, address.1, address.2, address.3);
        return None;
    }
    disks.push((endpoint.clone(), holder, senders));
    Some((wanted, Grant { name: DISK_CAP, object: Object::Endpoint(endpoint), rights: rights::RECEIVE, under: None, flags: 0 }))
}

/// The USB drivers look for the disk by themselves, for at most 25 s and the time that a disk needs to
/// spin up. One that has none lets go of its endpoint.
const USB_DISK_WAIT_MS: u64 = 45_000;

/// Wait for the USB disk with Toren on it, or for the one to install on. To install, every driver must
/// have made up its mind, and two disks are one too many: it would be a guess which one is meant.
#[inline(never)]
fn start_usb_disk() -> Option<Served> {
    let mut disks = core::mem::take(&mut *USB_DISKS.lock());
    let deadline = crate::sched::deadline_after_ms(USB_DISK_WAIT_MS);
    loop {
        disks.retain(|(endpoint, ..)| endpoint.receivers() != 0);
        let serving = disks.iter().filter(|(endpoint, ..)| endpoint.queue.lock().has_receiver()).count();
        let late = crate::time::ticks() >= deadline;
        if serving > 0 && (!install_boot() || serving == disks.len()) || disks.is_empty() || late {
            break;
        }
        crate::sched::sleep_ms(1);
    }
    let undecided = install_boot() && disks.len() > 1;
    let chosen = disks.iter().position(|(endpoint, ..)| endpoint.queue.lock().has_receiver()).filter(|_| !undecided);
    let Some(chosen) = chosen else {
        crate::println!("Disk: {}. The disks inside the computer are not used in this start.",
            if undecided { "more than one USB disk, so none is used: unplug all but one" } else { "no USB disk to use" });
        return None;
    };
    let (endpoint, holder, senders) = disks.swap_remove(chosen);
    crate::println!("Disk: a USB disk is used. The disks inside the computer are not.");
    let mut disks = [(0, 0); DRIVER_DISKS_MAX];
    disks[0] = senders;
    start_partition_server(&Arc::new(Controller { address: None, endpoint, holder, disks, count: 1, driver: None }), 0, false)
}

/// The hardware test boot: a normal boot serves only the disk it needs, so
/// before that the driver of every controller in `REAL_DISK_BUSES` runs once with `list`. It
/// prints each disk's model and size (serial hidden), touches no sector and
/// ends, so the log names all of the machine's disks (DOS-217).
#[inline(never)]
fn list_disks() {
    use crate::arch::pci::{DriverNote, note_driver};
    for bus in REAL_DISK_BUSES {
        let controllers = crate::arch::pci::disk_controllers(bus);
        let (name, kind, _) = disk_driver(bus);
        if controllers.is_empty() {
            continue;
        }
        let Ok(driver) = module(name) else {
            crate::println!("Disk: {name} module missing");
            continue;
        };
        for address in controllers {
            let (s, b, d, f) = address;
            let process = match crate::programs::start_pci_service(driver, address, "list", &[]) {
                Ok(process) => process,
                Err(e) => {
                    crate::println!("Disk: {kind} {s:04x}:{b:02x}:{d:02x}.{f} not listed: {e:?}");
                    continue;
                }
            };
            let deadline = crate::sched::deadline_after_ms(AHCI_READY_MS);
            while process.status().is_none() && crate::time::ticks() < deadline {
                crate::sched::sleep_ms(1);
            }
            match process.status() {
                Some(ExitStatus::Exited(DISKS_LISTED)) => note_driver(address, DriverNote::Listed),
                Some(ExitStatus::Exited(AHCI_NO_DISK)) => note_driver(address, DriverNote::NoDisk),
                // The kernel already recorded how the driver ended.
                Some(_) => {}
                None => {
                    note_driver(address, DriverNote::NotReady);
                    crate::println!("Disk: {kind} {s:04x}:{b:02x}:{d:02x}.{f} did not finish listing its disks");
                    continue;
                }
            }
            wait_retired(&process);
        }
    }
}

/// Where to look for a disk, in this order.
const DISK_BUSES: [DiskBus; 4] = [DiskBus::Virtio, DiskBus::Ahci, DiskBus::Nvme, DiskBus::Sd];
const REAL_DISK_BUSES: [DiskBus; 3] = [DiskBus::Ahci, DiskBus::Nvme, DiskBus::Sd];

/// The driver's boot module, the controller's name, and what it lacks without a disk.
fn disk_driver(bus: DiskBus) -> (&'static str, &'static str, &'static str) {
    match bus {
        DiskBus::Virtio => (DISK_DRIVER, "virtio-blk", "no disk"),
        DiskBus::Ahci => (AHCI_DRIVER, "AHCI", "no ATA disk"),
        DiskBus::Nvme => (NVME_DRIVER, "NVMe", "no active namespace"),
        DiskBus::Sd => (SD_DRIVER, "SD", "no card"),
    }
}

/// Apart from [`start_controllers`], whose frame is below a driver's start.
#[inline(never)]
fn say_controller(kind: &str, (s, b, d, f): (u16, u8, u8, u8), what: core::fmt::Arguments<'_>) {
    crate::println!("Disk: {kind} {s:04x}:{b:02x}:{d:02x}.{f} {what}");
}

/// The first `count` disks of `controller`, until the right one is found (or all, for the disk manager). `None`: no memory for the list.
#[inline(never)] // a whole `Served` must not be in the frame below a driver's start (`start_controllers`)
fn add_disks(controller: &Arc<Controller>, count: usize, disks: &mut Vec<Served>, managed: bool) -> Option<()> {
    for at in 0..count {
        disks.try_reserve(1).ok()?;
        disks.extend(start_partition_server(controller, at, managed));
        if !managed && decided(disks) {
            break;
        }
    }
    Some(())
}

/// Start the driver for `bus` on each such controller in turn, and a partition server for each of its disks,
/// until the disk is found ([`decided`]). None of them formats a real disk;
/// `tfs-server` never formats one behind them (no `FLAG_AUTO_FORMAT`). `None`: out of memory.
/// `managed`: all are for the disk manager, except the controller in use, which is given.
fn start_controllers(bus: DiskBus, disks: &mut Vec<Served>, managed: Option<&Option<Arc<Controller>>>) -> Option<()> {
    let controllers = crate::arch::pci::disk_controllers(bus);
    if controllers.is_empty() {
        return Some(());
    }
    let (name, kind, empty) = disk_driver(bus);
    let Ok(driver) = module(name) else {
        crate::println!("Disk: {name} module missing: no disk at {kind} is used");
        return Some(());
    };
    let used = managed.and_then(|used| used.as_ref()?.address);
    for address in controllers.into_iter().filter(|address| Some(*address) != used) {
        let endpoint = Endpoint::create()?;
        let count = Notification::create()?;
        let holder = Table::with_owner(0).ok()?;
        let root = Controller::root(&holder, &endpoint)?;
        let mut senders = [(0, 0); DRIVER_DISKS_MAX];
        for (pair, number) in senders.iter_mut().zip(1..) {
            *pair = Controller::senders(&holder, root, number)?;
        }
        holder.close(root).ok()?;
        let process = match start_block_driver(driver, address, &endpoint, &count) {
            Ok(process) => process,
            Err(e) => {
                say_controller(kind, address, format_args!("driver not started: {e:?}"));
                continue;
            }
        };
        // Serving means waiting on the endpoint; no disk means an exit.
        let deadline = crate::sched::deadline_after_ms(AHCI_READY_MS);
        while !endpoint.queue.lock().has_receiver() && process.status().is_none()
            && crate::time::ticks() < deadline
        {
            crate::sched::sleep_ms(1);
        }
        use crate::arch::pci::{DriverNote, note_driver};
        let status = process.status();
        let serving = status.is_none() && endpoint.queue.lock().has_receiver();
        match status {
            _ if serving => note_driver(address, DriverNote::Serving),
            Some(ExitStatus::Exited(AHCI_NO_DISK)) => note_driver(address, DriverNote::NoDisk),
            // The kernel already recorded how the driver died (DOS-186).
            Some(ExitStatus::Faulted(_) | ExitStatus::BadReturnAddress) => {}
            _ => note_driver(address, DriverNote::NotReady),
        }
        match status {
            _ if serving => {
                // Raised before the driver served.
                let count = (count.take_bits().count_ones() as usize).clamp(1, senders.len());
                say_controller(kind, address, format_args!("driver serves {count} disk(s)"));
                let controller = Arc::new(Controller { address: Some(address), endpoint, holder, disks: senders, count, driver: Some(process.clone()) });
                add_disks(&controller, count, disks, managed.is_some())?;
                if managed.is_none() && decided(disks) {
                    return Some(());
                }
            }
            Some(ExitStatus::Exited(AHCI_NO_DISK)) => say_controller(kind, address, format_args!("has {empty}")),
            status => say_controller(kind, address, format_args!("driver not ready: {status:?}")),
        }
        if status.is_some() {
            wait_retired(&process);
        }
    }
    Some(())
}

/// The partition server's argument: it learns a read-only disk from the driver's `INFO`.
fn partition_mode() -> &'static str {
    if update_boot() {
        "update"
    } else if install_boot() {
        "install"
    } else {
        "serve"
    }
}

/// The block drivers' argument: `install`, which lets the partition server write the partition
/// table, only in the installer's two boots (an update converts the table of an older
/// installation, and the partition server decides when), `readonly` in the hardware test boot.
fn driver_mode() -> &'static str {
    if install_boot() {
        "install"
    } else if READ_ONLY_BOOT.load(Ordering::Relaxed) {
        "readonly"
    } else {
        "serve"
    }
}

/// Before power-off or restart: stop the file service taking new requests
/// and wait until the one it is working on is answered. Every changing
/// request is its own TFS transaction, committed and flushed to the disk
/// before the reply (user/tfs-server), so an idle server leaves the pool
/// cleanly committed: the next boot mounts the last answered write. The
/// server process stays, blocked in `recv`, until the power goes.
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
    // A `start` in progress spawns the server; let it finish first.
    let deadline = crate::sched::deadline_after_ms(READY_WAIT_MS + AHCI_READY_MS);
    while STARTING.load(Ordering::Acquire) && crate::time::ticks() < deadline {
        crate::sched::sleep_ms(1);
    }
    let Some((endpoint, settings, server)) = SERVICE.lock().as_ref()
        .map(|s| (s.endpoint.clone(), s.settings.clone(), s.server.clone()))
    else {
        return;
    };
    // Each endpoint has its own serving thread; both finish their last
    // request (a settings save is a write and a rename, each committed).
    crate::ipc::close(&endpoint);
    crate::ipc::close(&settings);
    let deadline = crate::sched::deadline_after_ms(STOP_WAIT_MS);
    loop {
        if let Some(status) = server.status() {
            crate::println!("Files: the file service had already ended: {status:?}");
            return;
        }
        if crate::ipc::closed_and_idle(&endpoint) && crate::ipc::closed_and_idle(&settings) {
            crate::println!("Files: saved, file service stopped");
            return;
        }
        if crate::time::ticks() >= deadline {
            crate::println!("Files: warning: the file service did not finish its last request");
            return;
        }
        crate::sched::sleep_ms(1);
    }
}

/// A grant on the partition server's read-only endpoint (`block-ro`, SEND and GRANT,
/// transferable), for the user shell to pass to `fsread`. Starts the file service first (it
/// starts the disk driver). `None` without a served disk, and in the install boot.
pub fn foreign_grant() -> Option<Grant<'static>> {
    endpoint_grant(&FOREIGN, FOREIGN_CAP)
}

/// A grant on the partition server's FAT/exFAT write endpoint (`block-fat`, SEND and GRANT,
/// transferable). `None` without a served disk, and in the install boot. Holders: the user
/// shell, which passes it to `fsread` only for `foreign put/mkdir/rm`, and the test cases
/// ([`foreign_run`]). The partition server opens only FAT/exFAT partitions on it, never the
/// EFI system partition.
pub fn fat_grant() -> Option<Grant<'static>> {
    endpoint_grant(&FAT, FAT_CAP)
}

/// A send-only grant on the partition server's endpoint for the boot settings, for `settings-server` alone. `None` when
/// Toren was not started from a partition.
pub fn boot_conf_grant() -> Option<Grant<'static>> {
    Some(Grant { rights: rights::SEND, flags: 0, ..endpoint_grant(&CONF, CONF_CAP)? })
}

fn endpoint_grant(from: &Mutex<Option<ForeignDisk>>, name: &'static str) -> Option<Grant<'static>> {
    let _ = start();
    let guard = from.lock();
    let f = guard.as_ref()?;
    Some(Grant {
        name,
        object: Object::Endpoint(f.endpoint.clone()),
        rights: rights::SEND | rights::GRANT,
        under: Some((f.holder, f.send)),
        flags: flags::TRANSFERABLE,
    })
}

/// Run one `fsread` command (`list`, `ls 1 /`, `copy 1 /a.txt /b.txt`, ...) with the disk's
/// read-only endpoint and the file service: the test cases' way in (the user shell starts
/// `fsread` itself). Its output goes to the console.
#[cfg(feature = "test-cases")]
pub fn foreign_run(command: &str) -> Result<ExitStatus, Error> {
    let tfs = client_grant()?;
    let foreign = foreign_grant().ok_or(Error::NotInstalled)?;
    let process = match fat_grant() {
        Some(fat) => crate::programs::start_module(module(FSREAD)?, command, &[foreign, tfs, fat]),
        None => crate::programs::start_module(module(FSREAD)?, command, &[foreign, tfs]),
    }
    .map_err(Error::Start)?;
    process.wait(FSREAD_WAIT_MS).ok_or(Error::TimedOut)
}

/// Derive a send-only grant from the live file service.
pub fn client_grant() -> Result<Grant<'static>, Error> {
    start()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name: CAP, object: Object::Endpoint(service.endpoint.clone()), rights: rights::SEND, under: Some((service.holder, service.send)), flags: 0 })
}

/// The user shell's send-only grant (`crate::user_shell`): `TRANSFERABLE`, so it
/// can give a derived copy to each `tfs-client` it spawns (ADR-0030). It
/// reaches what an ordinary client reaches, never the settings directories.
pub fn shell_grant() -> Result<Grant<'static>, Error> {
    Ok(Grant { flags: flags::TRANSFERABLE, ..client_grant()? })
}

/// Derive a send-only grant named `name` on the settings endpoint, for
/// `settings-server` alone: its calls reach only the settings directories.
pub fn settings_grant(name: &'static str) -> Result<Grant<'static>, Error> {
    start()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name, object: Object::Endpoint(service.settings.clone()), rights: rights::SEND, under: Some((service.holder, service.settings_send)), flags: 0 })
}

/// A send-only grant on the secrets endpoint, for `vm-host` alone (`crate::virtual_guest::host`).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub fn secrets_grant() -> Result<Grant<'static>, Error> {
    start()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name: SECRETS_CAP, object: Object::Endpoint(service.secrets.clone()), rights: rights::SEND, under: Some((service.holder, service.secrets_send)), flags: 0 })
}

/// A send-only grant for the worker that starts installed apps (`crate::programs::installed_apps`) and nobody
/// else. A shell takes it for the file service, which answers what an app's start takes and refuses the rest.
pub fn apps_grant() -> Result<Grant<'static>, Error> {
    start()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name: CAP, object: Object::Endpoint(service.apps.clone()), rights: rights::SEND, under: Some((service.holder, service.apps_send)), flags: 0 })
}

/// The same for the package service (`crate::programs::app_library`) and nobody else: the file service gives it `/apps`.
pub fn packages_grant() -> Result<Grant<'static>, Error> {
    let grant = apps_grant()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { under: Some((service.holder, service.packages_send)), ..grant })
}

/// The same for the program that looks for updates (`crate::programs::update_watch`) and nobody else: 16 bytes of its own.
pub fn notes_grant() -> Result<Grant<'static>, Error> {
    let grant = apps_grant()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name: NOTES_CAP, under: Some((service.holder, service.notes_send)), ..grant })
}

/// The same for the service that fetches driver packages (`crate::programs::driver_service`) and nobody else: the file service gives it
/// `/system/drivers`.
#[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
pub fn drivers_grant() -> Result<Grant<'static>, Error> {
    let grant = apps_grant()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { under: Some((service.holder, service.drivers_send)), ..grant })
}

/// A send-only grant on the unlock endpoint: for the boot module `unlock`
/// (`crate::user_shell::unlock_disk`) and for the managed compositor, whose
/// view behind Ctrl+Alt+Del takes the password for changing system files
/// (ADR-0064). Nobody else.
pub fn unlock_grant() -> Result<Grant<'static>, Error> {
    start()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name: UNLOCK_CAP, object: Object::Endpoint(service.unlock.clone()), rights: rights::SEND, under: Some((service.holder, service.unlock_send)), flags: 0 })
}

/// An unbadged send-only grant named `name` on the powerbox endpoint (not
/// transferable): for the `powerbox` program (ADR-0037 step 4) and the
/// test case `tfs` ([`run_as_powerbox`]), nobody else.
pub fn powerbox_grant(name: &'static str) -> Result<Grant<'static>, Error> {
    start()?;
    let guard = SERVICE.lock();
    let service = guard.as_ref().ok_or(Error::NoMemory)?;
    Ok(Grant { name, object: Object::Endpoint(service.powerbox.clone()), rights: rights::SEND, under: Some((service.holder, service.powerbox_send)), flags: 0 })
}

/// `test=tfs`: run a `tfs-client` command with the powerbox's rights (its
/// `powerbox` self-check grants a file and uses it through the badge).
#[cfg(feature = "test-cases")]
pub fn run_as_powerbox(command: &str) -> Result<ExitStatus, Error> {
    run_with(command, powerbox_grant(CAP)?)
}

/// Run one file command (`ls /`, `cat /a.txt`, ...) through `tfs-client`,
/// starting the service first if needed. The client prints its output and
/// errors; the result is its exit status (0 = success).
#[cfg(feature = "test-cases")]
pub fn run(command: &str) -> Result<ExitStatus, Error> {
    run_with(command, client_grant()?)
}

/// `test=tfs`: run a file command with the settings service's rights, to
/// check that they reach the settings directories and nothing else.
#[cfg(feature = "test-cases")]
pub fn run_as_settings(command: &str) -> Result<ExitStatus, Error> {
    run_with(command, settings_grant(CAP)?)
}

#[cfg(feature = "test-cases")]
fn run_with(command: &str, grant: Grant<'static>) -> Result<ExitStatus, Error> {
    let client = crate::programs::start_module(module(CLIENT)?, command, &[grant]).map_err(Error::Start)?;
    client.wait(CLIENT_WAIT_MS).ok_or(Error::TimedOut)
}

/// Characters of the install confirmation code: no 0/O or 1/I.
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// This boot's install confirmation code, made on first use.
static INSTALL_CODE: Mutex<Option<[u8; 4]>> = Mutex::new(None);

/// The four-character code `install` shows and `install <code>` must repeat.
/// It is random and fixed for the boot, so it must be read off the screen:
/// a command typed from memory or copied from an earlier install is refused.
/// It guards against a reflexive install, not an attacker (who could type
/// anything at this console anyway), so a weak entropy source is acceptable.
pub fn install_code() -> [u8; 4] {
    *INSTALL_CODE.lock().get_or_insert_with(|| {
        let mut random = [0u8; 4];
        let _ = crate::entropy::fill(&mut random);
        random.map(|b| CODE_ALPHABET[usize::from(b) % CODE_ALPHABET.len()])
    })
}

/// `install [code]`: run `installer` with the Argon2id budget, this boot's
/// code, the language and keyboard layout for the installed disk's
/// `toren/boot.conf` (ADR-0028) and the typed text
/// (`argon2-kib=<budget> lang=<code> keymap=<code> <code> <typed>`, and before the code `card=all` or `card=part` for a
/// network card that is not fully shielded, ADR-0067, and `disk=usb` when the disk is a USB disk, or
/// `disk=stick` when it is the stick that the computer was started from). It gets
/// the endpoint of every disk's partition server only in the installer's boot; otherwise it
/// says how to get there and writes nothing. In the "Update Toren OS" boot the
/// arguments start with `mode=update`, and it updates the disk instead. To install it also gets
/// the apps that come with Toren, to read, if there is memory for its copy of them. `console` is lent to it for its
/// questions (the recovery key, the password) and its binding put back when
/// it ends; without one it erases nothing.
pub fn install(typed: &str, console: Option<TryArc<Terminal>>) -> Result<ExitStatus, Error> {
    install_driven(typed, console, None)
}

/// [`install`]; for the test cases, `drive` runs every 10 ms while the
/// installer runs (it reads the output and types the answers).
pub fn install_driven(typed: &str, console: Option<TryArc<Terminal>>, drive: Option<&mut dyn FnMut()>) -> Result<ExitStatus, Error> {
    let installer = module(INSTALLER)?;
    start()?;
    let binding = console.as_ref().and_then(|t| t.binding());
    let lent = console.as_ref().map(|t| Grant { name: "console", object: Object::Console(t.clone()), rights: rights::READ | rights::WRITE, under: None, flags: 0 });
    let process = start_installer(installer, typed, lent)?;
    wait_on_console(process, binding, console, drive)
}

/// The installer behind the window `setup` (docs/INSTALLER.md, "The window"), with the endpoint that the window asks it
/// on in place of a console, and `power` for its button "Restart". The same capabilities otherwise, and only in the boot
/// that installs.
pub fn install_for_window(requests: Grant) -> Result<Arc<Process>, Error> {
    if !install_boot() || update_boot() {
        return Err(Error::NotInstalled);
    }
    let power = crate::power::PowerCap::create().ok_or(Error::NoMemory)?;
    let power = Grant { name: crate::power::CAP, object: Object::Power(power), rights: rights::SEND, under: None, flags: 0 };
    start_installer(module(INSTALLER)?, "", [requests, power])
}

/// How many disks the disk manager shows at most: each takes two capabilities of its engine's startup block.
const MANAGED_MAX: usize = 8;
/// The names of their table keys there, beside [`INSTALL_CAPS`].
const KEY_CAPS: [&str; MANAGED_MAX] = ["key", "key2", "key3", "key4", "key5", "key6", "key7", "key8"];
/// The drivers that were started for the last disk manager. They end with it, and can be waited for.
static MANAGED: Mutex<Vec<Arc<Process>>> = Mutex::new(Vec::new());
/// Its disks are being started.
static MANAGING: AtomicBool = AtomicBool::new(false);

/// The engine of the disk manager (ADR-0078), in a normal start: `requests` is where its window asks it, and `asked` where the
/// desktop's view behind Ctrl+Alt+Del does. The drivers and partition servers of the disks that Toren does not use are
/// started for it, and end when it does, unless the disks inside the computer are to be left alone ([`usb_disk`]). The
/// drivers can take seconds to find their disks.
pub fn manage_disks(requests: Grant, asked: Grant) -> Result<Arc<Process>, Error> {
    if install_boot() {
        return Err(Error::NotInstalled);
    }
    start()?;
    if MANAGING.swap(true, Ordering::AcqRel) {
        return Err(Error::Busy);
    }
    let engine = start_manager(requests, asked);
    MANAGING.store(false, Ordering::Release);
    engine
}

#[inline(never)]
fn start_manager(requests: Grant, asked: Grant) -> Result<Arc<Process>, Error> {
    if INSTALLS.lock().as_ref().and_then(Weak::upgrade).is_some_and(|other| other.status().is_none()) {
        return Err(Error::Busy);
    }
    let last = core::mem::take(&mut *MANAGED.lock());
    for driver in last {
        wait_retired(&driver);
    }
    let own = OWN.lock().clone();
    let mut disks = Vec::new();
    if let Some((controller, mine)) = &own {
        for at in (0..controller.count).filter(|at| at != mine) {
            disks.extend(start_partition_server(controller, at, true));
        }
    }
    if !usb_disk() {
        let used = own.as_ref().map(|(controller, _)| controller.clone());
        for bus in DISK_BUSES {
            start_controllers(bus, &mut disks, Some(&used)).ok_or(Error::NoMemory)?;
        }
    }
    let mut grants = Vec::from([requests, asked]);
    let mut names = INSTALL_CAPS.into_iter().zip(KEY_CAPS);
    let mine = endpoint_grant(&MANAGE, MANAGE_CAP);
    if let (Some(block), Some((controller, at))) = (mine, &own)
        && let Some((name, key)) = names.next()
    {
        grants.push(Grant { name, flags: 0, ..block });
        grants.push(controller.key(*at, key));
    }
    let rest = MANAGED_MAX - usize::from(own.is_some());
    if disks.len() > rest {
        crate::println!("Disk: more than {MANAGED_MAX} disks: the last ones are not shown");
    }
    for (disk, (name, key)) in disks.iter().take(rest).zip(names) {
        grants.push(Grant { name, object: Object::Endpoint(disk.block.clone()), rights: rights::SEND | rights::GRANT, under: None, flags: 0 });
        grants.push(disk.way.0.key(disk.way.1, key));
    }
    let args = alloc::format!("memory-mib={}{}", crate::mm::stats().phys_total >> 20, if usb_disk() { " disk=usb" } else { "" });
    let process = crate::programs::start_module(module(DISK_MANAGER)?, &args, &grants).map_err(Error::Start)?;
    let mut drivers: Vec<Arc<Process>> = Vec::new();
    for driver in disks.iter().filter_map(|disk| disk.way.0.driver.as_ref()) {
        let is_used = own.as_ref().is_some_and(|(own, _)| own.driver.as_ref().is_some_and(|used| Arc::ptr_eq(used, driver)));
        if !is_used && !drivers.iter().any(|other| Arc::ptr_eq(other, driver)) {
            drivers.push(driver.clone());
        }
    }
    *MANAGED.lock() = drivers;
    *INSTALLS.lock() = Some(Arc::downgrade(&process));
    Ok(process)
}

/// The installer that runs: one at a time, since two would write on the same disk.
static INSTALLS: Mutex<Option<Weak<Process>>> = Mutex::new(None);

/// `with`: the console, or the window's endpoint and `power`.
fn start_installer<'a>(installer: &'static crate::limine::Module, typed: &str, with: impl IntoIterator<Item = Grant<'a>>) -> Result<Arc<Process>, Error> {
    let mut runs = INSTALLS.lock();
    if runs.as_ref().and_then(Weak::upgrade).is_some_and(|other| other.status().is_none()) {
        return Err(Error::Busy);
    }
    let code = install_code();
    let code = core::str::from_utf8(&code).unwrap_or("");
    // Hundreds of megabytes, which `make iso` ends with a whole page: a copy would take longer than the desktop waits for a window.
    let mut files = alloc::vec::Vec::new();
    files.try_reserve_exact(2).map_err(|_| Error::NoMemory)?;
    for (module, name, wanted) in [(SYSTEM_IMAGE, "system", install_boot()), (LINUX_APPS, "apps", install_boot() && !update_boot())] {
        let Some(file) = BootModuleGrant::find(module, name, INSTALLED_MAX).filter(|_| wanted) else {
            continue;
        };
        match file.in_place() {
            Some(file) => files.push(file),
            None => crate::println!("Installer: {module} does not end with a whole page, and is left out"),
        }
    }
    let budget = argon2_budget_kib(crate::mm::stats().phys_free);
    let lang = crate::user_shell::lang();
    let lang = if lang.is_empty() { "en" } else { lang.as_str() };
    let keymap = crate::arch::keymap().code();
    let mode = if update_boot() { "mode=update " } else { "" };
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    let card = crate::virtual_guest::host::exposed_card();
    #[cfg(not(all(feature = "hypervisor", target_arch = "x86_64")))]
    let card: Option<bool> = None;
    let card = card.map_or("", |all| if all { "card=all " } else { "card=part " });
    let disk = match usb_disk() {
        true if start_stick() => "disk=stick ",
        true => "disk=usb ",
        false => "",
    };
    let memory = crate::mm::stats().phys_total >> 20;
    let args = alloc::format!("{mode}{disk}argon2-kib={budget} memory-mib={memory} lang={lang} keymap={keymap} {card}{code} {typed}");
    let mut grants = alloc::vec::Vec::new();
    grants.try_reserve_exact(INSTALL_CAPS.len() + 2).map_err(|_| Error::NoMemory)?;
    grants.extend(with);
    for (block, name) in INSTALL_DISKS.lock().iter().cloned().zip(INSTALL_CAPS) {
        grants.push(Grant { name, object: Object::Endpoint(block), rights: rights::SEND | rights::GRANT, under: None, flags: 0 });
    }
    let process = crate::programs::start_module_with_boot_modules(installer, &args, &grants, &files).map_err(Error::Start)?;
    *runs = Some(Arc::downgrade(&process));
    Ok(process)
}

/// `update` in an ordinary boot (ADR-0058 step 3): run `updater` with a copy of the `downloaded` update file, or the one on a USB
/// stick, the system slot that is not running, and `console` for its question. It gets nothing
/// else, and the file has been read by then: its memory has no writer any more.
pub fn update(console: TryArc<Terminal>, downloaded: Option<TryArc<crate::mm::memobj::MemObject>>) -> Result<Result<ExitStatus, crate::usb_log::Trouble>, Error> {
    let updater = module(UPDATER)?;
    let turn = match crate::usb_log::Turn::take() {
        Ok(turn) => turn,
        Err(why) => return Ok(Err(why)),
    };
    let mut grants = alloc::vec::Vec::from([
        Grant { name: "console", object: Object::Console(console.clone()), rights: rights::READ | rights::WRITE, under: None, flags: 0 },
    ]);
    // Without a slot it says that Toren was not started from an installed disk.
    if let Some(slot) = endpoint_grant(&SLOT, SLOT_CAP) {
        let file = match downloaded.map_or_else(|| crate::usb_log::read_update(&turn), |file| crate::usb_log::copy_update(&file)) {
            Ok(file) => file,
            Err(why) => return Ok(Err(why)),
        };
        grants.push(Grant { flags: 0, ..slot });
        // It installs nothing without the answer.
        if let Ok(grant) = apps_grant()
            && let Some(service) = SERVICE.lock().as_ref()
        {
            grants.push(Grant { name: LOWEST_CAP, under: Some((service.holder, service.updates_send)), ..grant });
        }
        grants.push(Grant { name: "file", object: Object::Memory(file), rights: rights::READ | rights::MAP, under: None, flags: 0 });
    }
    let binding = console.binding();
    let process = crate::programs::start_module(updater, "", &grants).map_err(Error::Start)?;
    wait_on_console(process, binding, Some(console), None).map(Ok)
}

/// Wait for the end of a program that `console` was lent to: it binds the console to its own
/// notification, and the caller's `binding` comes back afterwards.
fn wait_on_console(
    process: Arc<Process>, binding: Option<(TryArc<Notification>, u64)>, console: Option<TryArc<Terminal>>,
    mut drive: Option<&mut dyn FnMut()>,
) -> Result<ExitStatus, Error> {
    let status = match drive.as_mut() {
        None => process.wait(INSTALL_WAIT_MS),
        Some(drive) => {
            let deadline = crate::time::uptime_ms() + INSTALL_WAIT_MS;
            loop {
                if let Some(s) = process.wait(10) {
                    break Some(s);
                }
                if crate::time::uptime_ms() >= deadline {
                    break None;
                }
                drive();
            }
        }
    };
    if let Some(t) = &console
        && status.is_some()
    {
        t.rebind(binding);
    }
    status.ok_or(Error::TimedOut)
}

/// Self-test of `tfs-server`'s Argon2id budget and the per-process page
/// limit it rides on:
///
/// - the budget is half the free RAM, in whole MiB, at most 1 GiB, and its
///   argument string is exact (`argon2-kib=<n>`);
/// - a process starts with the default limit, `raise_page_limit` only ever
///   raises it, and a smaller value leaves it as it is.
#[cfg(feature = "selftest")]
pub fn test_argon2_budget() -> bool {
    const MIB: u64 = 1024 * 1024;
    let mut ok = argon2_budget_kib(0) == 0
        && argon2_budget_kib(3 * MIB) == 1024
        && argon2_budget_kib(2 * MIB - 1) == 0
        && argon2_budget_kib(200 * MIB) == 100 * 1024
        && argon2_budget_kib(2048 * MIB) == 1024 * 1024
        && argon2_budget_kib(u64::MAX) == 1024 * 1024;
    let mut buf = [0u8; ARGS_MAX];
    ok &= server_args(1024 * 1024, 4 << 20, true, &mut buf) == "argon2-kib=1048576 wallpaper=4194304 original=1";
    ok &= server_args(0, 0, false, &mut buf) == "argon2-kib=0 wallpaper=0";
    let Some(hello) = crate::programs::find_any("hello") else { return false };
    let default = crate::process::default_page_limit(crate::mm::frame::Account::Apps);
    let mut limits = [0; 3];
    let mut status = None;
    // `hello` prints a line: keep it out of the console (and the `--json` output).
    crate::syscall::capture_debug_write(|| {
        let Ok(p) = crate::programs::start_any(hello, "") else { return };
        limits[0] = p.page_limit();
        p.raise_page_limit(default + 10);
        limits[1] = p.page_limit();
        p.raise_page_limit(default);
        limits[2] = p.page_limit();
        status = p.wait(15_000);
    });
    ok &= limits == [default, default + 10, default + 10] && status == Some(ExitStatus::Exited(0));
    if !ok {
        crate::test::line(format_args!("argon2_budget limits={limits:?} status={status:?}"));
    }
    ok
}
