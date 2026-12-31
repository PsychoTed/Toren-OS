// SPDX-License-Identifier: MIT OR Apache-2.0
//! A USB disk as the system's own disk, next to the keyboard, mouse and network adapter on the same
//! controller (docs/STORAGE_DRIVERS.md "USB disks"). A computer usually has one xHCI controller, and
//! one driver has it.
//!
//! The disk has a thread of its own, which looks at the USB disks, chooses one (`crate::choose`) and
//! then serves it like any other disk driver. It rings its own doorbell and waits for its own
//! transfers, but the events and the command ring belong to the main loop: `crate::mailbox` is
//! between them. A slow disk therefore never holds up a key.

use super::super::{BAR_VA, Event, EventRegisters, Rings, RootPorts, report};
use super::storage::{self, Bulk, Bus, MAX_DISKS, TRANSFER_TIMEOUT_NS, UsbDisk};
use super::{ActiveSlot, Endpoint0, Slots};
use crate::choose::{Choice, HEAD, Wanted, choose, fits};
use crate::mailbox::{Ended, Mailbox};
use crate::serve::Access;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::*, fence};
use libtoren::{Deadline, Handle, Notification, OwnedHandle, clock_get};

const NAME: &str = "usb-disk";
/// Above the windows of `disk-serve.rs`.
const STACK_VA: u64 = 0x5800_0000;
const STACK_BYTES: u64 = 64 * 1024;
const HEAD_VA: u64 = 0x5810_0000;
/// `mem_map`: writable.
const WRITABLE: u64 = 1;
/// How long a disk may take to appear, and how long the install boot waits for a second one before
/// it takes the only one there is.
const LATEST_NS: u64 = 25_000_000_000;
const SETTLE_NS: u64 = 3_000_000_000;
/// The bit with which this thread wakes the main loop. Only not the interrupt's.
const WAKE_MAIN: u64 = 1 << 1;

/// A storage device that the main loop has set up.
#[derive(Clone, Copy)]
struct Found {
    device: Endpoint0,
    bulk: Bulk,
}

struct Shared {
    mailbox: Mailbox,
    /// Written by the main loop before the device's bit in `published` is set, and never again.
    found: UnsafeCell<[Option<Found>; MAX_DISKS as usize]>,
    published: AtomicU32,
    gone: AtomicU32,
    /// The devices that were there from the start have all been published.
    scanned: AtomicBool,
    /// No disk has been chosen yet.
    wanted: AtomicBool,
    /// Notifications: the main loop's, which is also its interrupt, and the thread's.
    main: AtomicU32,
    thread: AtomicU32,
}
// SAFETY: `found` is only read where `published` says that it is written for good.
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared {
    mailbox: Mailbox::new(),
    found: UnsafeCell::new([None; MAX_DISKS as usize]),
    published: AtomicU32::new(0),
    gone: AtomicU32::new(0),
    scanned: AtomicBool::new(false),
    wanted: AtomicBool::new(false),
    main: AtomicU32::new(0),
    thread: AtomicU32::new(0),
};

fn signal(who: &AtomicU32, bits: u64) {
    if let Ok(handle) = Handle::from_raw(who.load(Relaxed)) {
        let _ = Notification(handle).signal(bits);
    }
}

/// Whether a storage device that comes now is of any use.
pub(super) fn is_wanted() -> bool {
    SHARED.wanted.load(Relaxed)
}

/// What the thread is started with. It leaves it on its stack.
struct Job {
    disk: Handle,
    wanted: Wanted,
    wake: OwnedHandle,
}

struct JobCell(UnsafeCell<Option<Job>>);
// SAFETY: written before the thread starts, and then only the thread takes it.
unsafe impl Sync for JobCell {}
static JOB: JobCell = JobCell(UnsafeCell::new(None));

/// Start the disk's thread. `irq` is the notification that the main loop waits on. Once per process.
pub(in crate::target) fn start(
    disk: Handle,
    wanted: Wanted,
    irq: Notification,
) -> Result<(), &'static str> {
    let wake = Notification::create().map_err(|_| "notification")?;
    SHARED.main.store(irq.0.raw(), Relaxed);
    SHARED.thread.store(wake.handle().raw(), Relaxed);
    SHARED.wanted.store(true, Relaxed);
    // SAFETY: the thread does not exist yet.
    unsafe { *JOB.0.get() = Some(Job { disk, wanted, wake }) };
    let stack = libtoren::window(STACK_VA);
    // SAFETY: both ranges are reserved for this thread.
    unsafe {
        libtoren::mem_map(stack, STACK_BYTES, WRITABLE)
            .and_then(|_| libtoren::mem_map(libtoren::window(HEAD_VA), HEAD as u64, WRITABLE))
            .and_then(|_| {
                libtoren::thread_create(disk_thread as *const () as u64, stack + STACK_BYTES, 0)
            })
    }
    .map(|_| ())
    .map_err(|_| "no thread for the USB disk")
}

/// Tell the thread about new storage devices and those that have gone. The main loop calls it on
/// every turn, and does what the thread asked for.
pub(in crate::target) fn service(
    io: &EventRegisters<'_>,
    rings: &mut Rings,
    ports: &mut RootPorts,
    slots: &mut Slots,
) {
    let published = SHARED.published.load(Relaxed);
    let mut news = !SHARED.scanned.swap(true, Relaxed);
    let mut now = published;
    for slot in slots.iter().flatten() {
        let Some(bulk) = slot.storage else { continue };
        if now & (1 << bulk.number) == 0 {
            // SAFETY: the entry is not published, so the thread does not read it.
            unsafe {
                (&raw mut (*SHARED.found.get())[bulk.number as usize]).write(Some(Found {
                    device: slot.endpoint,
                    bulk,
                }));
            }
            now |= 1 << bulk.number;
        }
    }
    if now != published {
        SHARED.published.store(now, Release);
        news = true;
    }
    let mut left = now & !SHARED.gone.load(Relaxed);
    while left != 0 {
        let number = left.trailing_zeros();
        left &= left - 1;
        let there = slots
            .iter()
            .flatten()
            .any(|slot| !slot.retiring() && slot.storage.is_some_and(|bulk| bulk.number == number));
        if there {
            continue;
        }
        SHARED.gone.fetch_or(1 << number, Release);
        fence(SeqCst);
        SHARED.mailbox.lose(number);
        news = true;
    }
    if let Some((number, how)) = SHARED.mailbox.asked() {
        let its = |slot: &&mut ActiveSlot| {
            !slot.retiring() && slot.storage.is_some_and(|bulk| bulk.number == number)
        };
        let done = match slots.iter_mut().flatten().find(its) {
            Some(slot) => storage::repair(io, rings, ports, slot, how),
            None => Err("the disk has gone"),
        };
        if let Err(error) = done {
            report(format_args!("xhci-driver: USB storage recovery: {error}\n"));
        }
        news |= SHARED.mailbox.answer(done.is_ok());
    }
    if news {
        signal(&SHARED.thread, 1);
    }
}

/// Whether [`service`] has something to do that no event tells the main loop.
pub(in crate::target) fn is_waiting() -> bool {
    SHARED.mailbox.is_asked()
}

/// A transfer of the storage device in `slot` ended.
pub(in crate::target) fn complete(slot: &ActiveSlot, event: &Event) {
    let Some(bulk) = slot.storage else { return };
    let ended = Ended {
        code: event.code,
        residual: event.residual,
    };
    if SHARED
        .mailbox
        .deliver(bulk.number, event.endpoint, event.pointer, ended)
    {
        signal(&SHARED.thread, 1);
    }
}

fn found(number: u32) -> Option<Found> {
    if SHARED.published.load(Acquire) & (1 << number) == 0 {
        return None;
    }
    // SAFETY: published, so nobody writes it any more.
    unsafe { (&raw const (*SHARED.found.get())[number as usize]).read() }
}

fn is_gone(number: u32) -> bool {
    SHARED.gone.load(Acquire) & (1 << number) != 0
}

/// The disk's side of the mailbox.
struct Beside {
    wake: Notification,
}

impl Beside {
    fn wait(&self) -> Result<Ended, &'static str> {
        let end = clock_get()
            .map_err(|_| "clock")?
            .saturating_add(TRANSFER_TIMEOUT_NS);
        loop {
            if let Some(answer) = SHARED.mailbox.take() {
                return answer.map_err(|()| "the USB disk has gone or could not be recovered");
            }
            if self.wake.wait(Deadline::At(end)).is_err() {
                SHARED.mailbox.give_up();
                return Err("USB storage transfer timed out");
            }
        }
    }
}

impl Bus for Beside {
    fn transfer(
        &mut self,
        device: &Endpoint0,
        bulk: &Bulk,
        dci: u32,
        pointer: u64,
        publish: impl FnOnce(),
    ) -> Result<Ended, &'static str> {
        SHARED.mailbox.expect(bulk.number, dci, pointer);
        // Whichever of this and the main loop comes last sees what the other did.
        fence(SeqCst);
        if is_gone(bulk.number) {
            SHARED.mailbox.give_up();
            return Err("the USB disk has gone");
        }
        publish();
        let doorbell = BAR_VA + device.doorbell + u64::from(device.slot) * 4;
        // SAFETY: the main loop has rung this slot's doorbell, so the register is mapped, and no
        // mapping of the registers is ever removed. If the disk goes just now, the slot has no such
        // endpoint, or one without a new transfer, and nothing happens.
        unsafe {
            core::ptr::without_provenance_mut::<u32>(libtoren::window(doorbell) as usize)
                .write_volatile(dci);
        }
        self.wait()
    }

    fn repair(&mut self, bulk: &Bulk, how: u64) -> Result<(), &'static str> {
        SHARED.mailbox.ask(bulk.number, how);
        signal(&SHARED.main, WAKE_MAIN);
        self.wait().map(|_| ())
    }

    fn pause(&self, ms: u64) {
        let Ok(now) = clock_get() else { return };
        let end = now.saturating_add(ms * 1_000_000);
        while clock_get().is_ok_and(|now| now < end) {
            let _ = self.wake.wait(Deadline::At(end));
        }
    }
}

libtoren::thread_entry!("xhci_disk_thread", disk_main);
unsafe extern "C" {
    #[link_name = "xhci_disk_thread"]
    fn disk_thread();
}

extern "C" fn disk_main(_: u64) -> ! {
    // SAFETY: written before this thread started, and nobody else takes it.
    if let Some(job) = unsafe { (*JOB.0.get()).take() } {
        let endpoint = libtoren::Endpoint(job.disk);
        let access = match job.wanted {
            Wanted::Running(_) => Access::Serve,
            Wanted::Install(_) | Wanted::Stick(_) => Access::Install,
        };
        let chosen = find(&job);
        SHARED.wanted.store(false, Relaxed);
        if let Some(mut disk) = chosen
            && let Err(error) =
                crate::serve::serve(core::slice::from_mut(&mut disk), endpoint, NAME, access)
        {
            report(format_args!(
                "xhci-driver: USB disk service ended: {error}\n"
            ));
        }
        // The kernel sees that there is no disk here. The keyboard goes on.
        let _ = job.disk.close();
        core::mem::forget(job.wake);
    }
    libtoren::thread_exit()
}

/// Look at every USB disk, also those that come late, until it is clear which one to use.
fn find(job: &Job) -> Option<UsbDisk<Beside>> {
    let wake = Notification(job.wake.handle());
    let start = clock_get().ok()?;
    let settle = match job.wanted {
        Wanted::Running(_) => start,
        Wanted::Install(_) | Wanted::Stick(_) => start.saturating_add(SETTLE_NS),
    };
    let latest = start.saturating_add(LATEST_NS);
    // SAFETY: mapped before this thread started, for it alone.
    let head =
        unsafe { core::slice::from_raw_parts_mut(libtoren::window(HEAD_VA) as *mut u8, HEAD) };
    let mut disks = [const { None }; MAX_DISKS as usize];
    let (mut looked, mut fitting) = (0u32, 0u32);
    loop {
        while let Some(number) = (0..MAX_DISKS).find(|number| {
            looked & (1 << number) == 0 && SHARED.published.load(Acquire) & (1 << number) != 0
        }) {
            looked |= 1 << number;
            let Some(Found { device, bulk }) = found(number) else {
                continue;
            };
            let opened = UsbDisk::open(Beside { wake }, device, bulk).and_then(|mut disk| {
                disk.head(head)?;
                Ok(disk)
            });
            match opened {
                Ok(disk) => {
                    let fits = fits(job.wanted, head, disk.block_size());
                    report(format_args!(
                        "xhci-driver: USB disk \"{}\", {} MiB: {}\n",
                        disk.name(),
                        disk.mebibytes(),
                        match (job.wanted, fits) {
                            (Wanted::Running(_), true) => "Toren was started from it",
                            (Wanted::Running(_), false) => "Toren was not started from it",
                            (Wanted::Install(_), true) => "Toren can be installed on it",
                            (Wanted::Install(_), false) | (Wanted::Stick(_), true) => {
                                "this is what the computer started from"
                            }
                            (Wanted::Stick(_), false) => "not the stick that was started from",
                        }
                    ));
                    fitting |= u32::from(fits) << number;
                    disks[number as usize] = Some(disk);
                }
                Err(error) => report(format_args!(
                    "xhci-driver: a USB disk cannot be used: {error}\n"
                )),
            }
        }
        for number in 0..MAX_DISKS {
            if fitting & (1 << number) != 0 && is_gone(number) {
                fitting &= !(1 << number);
            }
        }
        let now = clock_get().ok()?;
        let settled = SHARED.scanned.load(Relaxed) && now >= settle;
        match choose(fitting, settled, now >= latest) {
            Choice::Use(number) => return disks[number].take(),
            Choice::Nothing => {
                report(format_args!("xhci-driver: no USB disk for Toren here\n"));
                return None;
            }
            Choice::TooMany(count) => {
                report(format_args!(
                    "xhci-driver: {count} USB disks could be the one that is meant, so none is \
                     used. Unplug all but one and restart\n"
                ));
                return None;
            }
            Choice::Wait => {
                let until = if now < settle { settle } else { latest };
                let _ = wake.wait(Deadline::At(until));
            }
        }
    }
}
