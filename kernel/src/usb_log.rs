// SPDX-License-Identifier: MIT OR Apache-2.0

//! A log saved on a USB stick (ADR-0046 section 4): `log save` and the hardware test
//! (docs/HWTEST.md). It becomes a new file in the root of the partition named `TOREN-LOGS`.
//!
//! No other disk can be reached. The only driver here is `xhci-driver storage`, which has nothing
//! but a USB controller. On it sits a `part-server` of its own, which never writes to a partition
//! table or an EFI system partition, and `fsread` opens only the partition with that name.
//!
//! The controller belongs to the driver of the USB keyboard and mouse, so [`save`] ends that
//! driver first and starts it again afterwards, whatever happened in between.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::cap::{Endpoint, Object, Table, rights};
use crate::fs::{RETIRE_WAIT_MS, module, wait_retired};
use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::mm::{PAGE_SIZE, phys_to_virt};
use crate::process::{ExitStatus, Process};
use crate::programs::{Grant, start_module, start_pci_service};
use crate::sync::Mutex;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::AtomicU64;

type Address = (u16, u8, u8, u8);

/// The largest log. The shell's holds at most a few hundred KiB.
pub const MAX_BYTES: u64 = 1024 * 1024;
/// A stick that answers does it in a few seconds. The keyboard is away meanwhile.
const FIND_WAIT_MS: u64 = 30_000;
const WRITE_WAIT_MS: u64 = 60_000;
/// More USB disks on one controller than this are not looked at, and that is said.
const MAX_DISKS: usize = 8;
/// `xhci-driver storage <n>` when there is no such disk, and `fsread findlog` when the disk has
/// no partition with the name.
const NONE_HERE: ExitStatus = ExitStatus::Exited(3);
/// `fsread` when the disk has two of them.
const TWO_HERE: ExitStatus = ExitStatus::Exited(4);

/// Why there is no file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trouble {
    /// Something that no user can do anything about: no memory, a missing boot module.
    Other(&'static str),
    NoPartition,
    TwoPartitions,
    Unusable,
    NoAnswer,
    Busy,
    UsbOff,
}
use Trouble::{NoAnswer, NoPartition, Other, TwoPartitions, Unusable};

impl Trouble {
    pub fn text(self) -> &'static str {
        match self {
            Other(text) => text,
            NoPartition => "no USB stick has a partition named TOREN-LOGS",
            TwoPartitions => "two partitions are named TOREN-LOGS",
            Unusable => "the USB stick could not be used (the lines above say why)",
            NoAnswer => "the USB stick did not answer in time",
            Trouble::Busy => "a log is being saved already",
            Trouble::UsbOff => "USB is off in this boot entry",
        }
    }

    /// The number in `launch`'s answer (docs/ABI.md).
    pub fn number(self) -> u64 {
        match self {
            Other(_) => 0,
            NoPartition => 1,
            TwoPartitions => 2,
            Unusable => 3,
            NoAnswer => 4,
            Trouble::Busy => 5,
            Trouble::UsbOff => 6,
        }
    }
}

impl core::fmt::Display for Trouble {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.text())
    }
}

const NO_MEMORY: Trouble = Other("no memory");

static SAVING: Mutex<bool> = Mutex::new(false);

/// `<machine>-<YYYYMMDD>-<HHMMSS>.txt`, by the machine's own clock.
pub fn file_name(machine: &str) -> String {
    let when = crate::time::date().map_or(String::from("nodate"), |(t, _)| {
        alloc::format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
    });
    alloc::format!("{machine}-{when}.txt")
}

/// `log save`: the first `len` bytes of the caller's `text` as a new file, whose name is the answer.
/// They are copied first, so the caller cannot change them while they are written.
pub fn save(text: &MemObject, len: u64) -> Result<String, Trouble> {
    if len == 0 || len > MAX_BYTES || len > text.pages().saturating_mul(PAGE_SIZE) {
        return Err(Other("the log is empty or too large"));
    }
    if core::mem::replace(&mut *SAVING.lock(), true) {
        return Err(Trouble::Busy);
    }
    let machine = crate::smbios::read().map_or(String::from("unknown"), |id| id.machine_id);
    let name = file_name(&machine);
    let result = copy(len, |index, page| {
        // SAFETY: `text` is alive and has the page (its size is checked above). Its owner may write
        // to it meanwhile, which only changes what the copy holds.
        unsafe { core::ptr::copy_nonoverlapping(phys_to_virt(text.frame(index)), page, PAGE_SIZE as usize) }
    })
    .and_then(|log| without_usb_input(|| write(&name, len, &log)));
    *SAVING.lock() = false;
    result.map(|()| name)
}

/// The hardware test: before the USB keyboard's driver has started.
#[cfg(feature = "selftest")]
pub fn save_bytes(name: &str, text: &[u8]) -> Result<(), Trouble> {
    let len = text.len() as u64;
    let log = copy(len, |index, page| {
        let rest = text.chunks(PAGE_SIZE as usize).nth(index as usize).unwrap_or(&[]);
        // SAFETY: `page` is a whole page that nobody else has, and `rest` at most as long.
        unsafe { core::ptr::copy_nonoverlapping(rest.as_ptr(), page, rest.len()) }
    })?;
    write(name, len, &log)
}

/// A new memory object with room for `len` bytes, its pages filled by `fill`.
fn copy(len: u64, fill: impl Fn(u64, *mut u8)) -> Result<TryArc<MemObject>, Trouble> {
    let pages = len.div_ceil(PAGE_SIZE).max(1);
    let object = MemObject::create(crate::mm::frame::Account::Kernel, pages, &Arc::new(AtomicU64::new(0)), 0, pages).map_err(|_| NO_MEMORY)?;
    for index in 0..pages {
        // No capability or mapping of the object exists yet.
        fill(index, phys_to_virt(object.frame(index)));
    }
    Ok(object)
}

/// Run `f` while no driver has the USB controllers.
fn without_usb_input<T>(f: impl FnOnce() -> Result<T, Trouble>) -> Result<T, Trouble> {
    let drivers = crate::arch::pci::stop_usb_input().ok_or(Trouble::UsbOff)?;
    for driver in &drivers {
        wait_retired(driver);
    }
    drop(drivers);
    crate::input::release_pushed();
    let result = f();
    crate::arch::pci::start_usb_input();
    result
}

/// Look at every USB disk, then write to the one that has the partition. Two of them are an
/// error: it would be a guess which one is meant.
fn write(name: &str, len: u64, log: &TryArc<MemObject>) -> Result<(), Trouble> {
    let mut place = None;
    let mut trouble = None;
    for address in crate::arch::pci::xhci_controllers() {
        for disk in 0..=MAX_DISKS {
            if disk == MAX_DISKS {
                crate::println!("Log: only the first {MAX_DISKS} USB disks of a controller are looked at");
                break;
            }
            match on_disk(address, disk, "findlog", None, FIND_WAIT_MS) {
                Ok(Outcome::Done) if place.is_some() => return Err(TwoPartitions),
                Ok(Outcome::TwoPartitions) => return Err(TwoPartitions),
                Ok(Outcome::Done) => place = Some((address, disk)),
                Ok(Outcome::NoPartition) => {}
                Ok(Outcome::NoDisk) => break,
                // A disk that does not work must not hide one that does.
                Err(why) => {
                    crate::println!(
                        "Log: USB disk {disk} at {:04x}:{:02x}:{:02x}.{}: {why}",
                        address.0, address.1, address.2, address.3
                    );
                    trouble = Some(why);
                }
            }
        }
    }
    let (address, disk) = place.ok_or(trouble.unwrap_or(NoPartition))?;
    match on_disk(address, disk, &alloc::format!("putlog {len} {name}"), Some(log), WRITE_WAIT_MS)? {
        Outcome::Done => Ok(()),
        _ => Err(Other("the USB stick was changed")),
    }
}

enum Outcome {
    Done,
    NoPartition,
    TwoPartitions,
    NoDisk,
}

/// Run one `fsread` command on USB disk number `disk` of a controller. When this returns the
/// controller is free again.
fn on_disk(
    address: Address,
    disk: usize,
    command: &str,
    log: Option<&TryArc<MemObject>>,
    wait_ms: u64,
) -> Result<Outcome, Trouble> {
    let raw = endpoint()?;
    // Holds a sender until the partition server has its own, or the driver would see no client.
    let raw_holder = Table::with_owner(0).map_err(|_| NO_MEMORY)?;
    raw_holder.insert_root(Object::Endpoint(raw.clone()), rights::SEND, 0).map_err(|_| NO_MEMORY)?;
    let driver = start_pci_service(
        module("xhci-driver").map_err(|_| Other("xhci-driver module missing"))?,
        address,
        &alloc::format!("storage {disk}"),
        &[grant("disk", &raw, rights::RECEIVE)],
    )
    .map_err(|_| Other("USB driver not started"))?;
    let result = match until_serving(&driver, &raw) {
        Ok(()) => through_partitions(&raw, raw_holder, command, log, wait_ms),
        Err(Some(NONE_HERE)) => Ok(Outcome::NoDisk),
        Err(Some(_)) => Err(Unusable),
        Err(None) => {
            driver.kill();
            Err(NoAnswer)
        }
    };
    // Its last client is gone, so it stops the controller and ends.
    drop(raw);
    end(&driver);
    wait_retired(&driver);
    result
}

/// Wait until the driver has its disk ready. `Err` if it ended instead, or did neither in time.
fn until_serving(driver: &Process, raw: &Endpoint) -> Result<(), Option<ExitStatus>> {
    let deadline = crate::sched::deadline_after_ms(FIND_WAIT_MS);
    while !raw.queue.lock().has_receiver() {
        if let Some(status) = driver.wait(10) {
            return Err(Some(status));
        }
        if crate::time::ticks() >= deadline {
            return Err(None);
        }
    }
    Ok(())
}

fn through_partitions(
    raw: &TryArc<Endpoint>,
    raw_holder: Table,
    command: &str,
    log: Option<&TryArc<MemObject>>,
    wait_ms: u64,
) -> Result<Outcome, Trouble> {
    let (block, read, fat) = (endpoint()?, endpoint()?, endpoint()?);
    let holder = Table::with_owner(0).map_err(|_| NO_MEMORY)?;
    let send = rights::SEND | rights::GRANT;
    let insert = |e: &TryArc<Endpoint>| {
        holder.insert_root(Object::Endpoint(e.clone()), send, 0).map_err(|_| NO_MEMORY)
    };
    insert(&block)?;
    let (read_send, fat_send) = (insert(&read)?, insert(&fat)?);
    let server = start_module(
        module("part-server").map_err(|_| Other("part-server module missing"))?,
        "serve",
        &[
            grant("disk", raw, send),
            grant("block", &block, rights::RECEIVE),
            grant("block-ro", &read, rights::RECEIVE),
            grant("block-fat", &fat, rights::RECEIVE),
        ],
    )
    .map_err(|_| Other("partition server not started"))?;
    drop(raw_holder);
    let mut grants = alloc::vec::Vec::from([
        Grant { under: Some((&holder, read_send)), ..grant("block-ro", &read, send) },
        Grant { under: Some((&holder, fat_send)), ..grant("block-fat", &fat, send) },
    ]);
    if let Some(log) = log {
        let object = Object::Memory(log.clone());
        grants.push(Grant { name: "log", object, rights: rights::READ | rights::MAP, under: None, flags: 0 });
    }
    let status = module("fsread")
        .map_err(|_| Other("fsread module missing"))
        .and_then(|fsread| start_module(fsread, command, &grants).map_err(|_| Other("fsread not started")))
        .map(|client| {
            let status = client.wait(wait_ms);
            if status.is_none() {
                client.kill();
            }
            status
        });
    drop(grants);
    // The server's last client is gone.
    drop(holder);
    drop((block, read, fat));
    if matches!(status, Ok(None) | Err(_)) {
        server.kill();
    }
    end(&server);
    match status? {
        Some(ExitStatus::Exited(0)) => Ok(Outcome::Done),
        Some(NONE_HERE) => Ok(Outcome::NoPartition),
        Some(TWO_HERE) => Ok(Outcome::TwoPartitions),
        Some(_) => Err(Unusable),
        None => Err(NoAnswer),
    }
}

fn endpoint() -> Result<TryArc<Endpoint>, Trouble> {
    Endpoint::create().ok_or(NO_MEMORY)
}

fn grant<'a>(name: &'static str, endpoint: &TryArc<Endpoint>, rights: u32) -> Grant<'a> {
    Grant { name, object: Object::Endpoint(endpoint.clone()), rights, under: None, flags: 0 }
}

/// Wait until a program without clients has ended by itself, and end it if it does not.
fn end(process: &Process) -> Option<ExitStatus> {
    let status = process.wait(RETIRE_WAIT_MS);
    if status.is_none() {
        crate::println!("Log: {} did not end by itself", process.name());
        process.kill();
    }
    status
}
