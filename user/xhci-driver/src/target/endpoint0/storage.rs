// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB mass storage: one Bulk-Only Transport device with SCSI commands (`crate::bot`), served as a
//! disk over the `disk` endpoint (`../../../disk-serve.rs`). Its bulk rings, CBW and CSW live in a
//! DMA page of its own (`STORAGE_DMA_OFFSET`), the data of the disk in use in one naturally aligned
//! 64 KiB DMA range (`STORAGE_DATA_OFFSET`), so one Normal TRB carries a whole transfer. One command
//! at a time; after a device error the disk fails closed.
//!
//! In the `storage` mode (docs/HWTEST.md) the controller has nothing else to do ([`Alone`]). Next to
//! a keyboard and mouse the disk has a thread of its own (`disk.rs`).

use super::super::{
    DMA_VA, EventRegisters, LINK, PORT_STATUS_CHANGE, Rings, RootPorts, STORAGE_DATA_OFFSET,
    STORAGE_DMA_OFFSET, SUCCESS, TOGGLE_CYCLE, TRB_SIZE, dma_write, dma_write_pair, report,
};
use super::{
    ActiveSlot, BulkEndpoint, Endpoint0, IOC, NORMAL, RESET_ENDPOINT, SET_DEQUEUE, SHORT_PACKET,
    STALL, TRANSFER_EVENT,
};
use crate::bot::{self, Capacity, Status};
use crate::descriptor::BulkOnly;
use crate::layout::Cursor;
use crate::mailbox::Ended;
use core::sync::atomic::Ordering;
use libtoren::dma::fence;

/// TRBs per bulk ring, the last one the Link TRB.
const RING_ENTRIES: u64 = 16;
const RING_SLOTS: u64 = RING_ENTRIES - 1;
const OUT_RING: u64 = 0;
const IN_RING: u64 = RING_ENTRIES * TRB_SIZE;
const CBW: u64 = 2 * RING_ENTRIES * TRB_SIZE;
const CSW: u64 = CBW + 64;
const _: () = assert!(CSW + 64 <= super::super::PAGE);
pub(in crate::target) const DATA_BYTES: u64 = 64 * 1024;
/// Transfers of disks that can end while the main loop waits for something else: that of the disk in
/// use, and for each of the others the one that was given up.
pub(in crate::target) const TRANSFERS: usize = MAX_DISKS as usize;
/// Devices with a page of their own. More are not used.
pub(in crate::target) const MAX_DISKS: u32 = 8;
/// A bulk transfer, a stick's slow first write included, never takes longer.
pub(super) const TRANSFER_TIMEOUT_NS: u64 = 20_000_000_000;
const ENDPOINT_HALTED: u32 = 2;

/// The configured bulk endpoints of a storage device.
#[derive(Clone, Copy)]
pub(in crate::target) struct Bulk {
    info: BulkOnly,
    out_dci: u32,
    in_dci: u32,
    /// Its DMA page's number, which no other device gets.
    pub(super) number: u32,
}

impl Endpoint0 {
    /// Add the bulk endpoints to the slot, then SET_CONFIGURATION (`value`). The storage
    /// rings are zeroed first. `None`: there is no page left for it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn configure_bulk(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: &mut Cursor,
        value: u8,
        info: BulkOnly,
    ) -> Result<Option<Bulk>, &'static str> {
        let number = rings.disks;
        if number == MAX_DISKS {
            report(format_args!(
                "xhci-driver: {} USB mass storage skipped: {MAX_DISKS} others came before it\n",
                self.location
            ));
            return Ok(None);
        }
        rings.disks += 1;
        let page = u64::from(number) * super::super::PAGE;
        for offset in (0..super::super::PAGE).step_by(4) {
            dma_write(STORAGE_DMA_OFFSET + page + offset, 0);
        }
        let output = BulkEndpoint {
            address: info.bulk_out,
            packet: info.out_packet,
            ring: self.storage_dma + page + OUT_RING,
        };
        let input = BulkEndpoint {
            address: info.bulk_in,
            packet: info.in_packet,
            ring: self.storage_dma + page + IN_RING,
        };
        self.configure_bulk_pair(io, rings, ports, transfer, value, [output, input], None)?;
        report(format_args!(
            "xhci-driver: {} USB mass storage interface={} bulk in={:#04x}/{} out={:#04x}/{}\n",
            self.location,
            info.interface,
            info.bulk_in,
            info.in_packet,
            info.bulk_out,
            info.out_packet,
        ));
        Ok(Some(Bulk {
            info,
            out_dci: output.dci(),
            in_dci: input.dci(),
            number,
        }))
    }
}

/// What a disk cannot do without the controller.
pub(in crate::target) trait Bus {
    /// Start a transfer on bulk endpoint `dci` of the device: `publish` hands its TRB, at the device
    /// address `pointer`, to the controller. Then wait until it ends.
    fn transfer(
        &mut self,
        device: &Endpoint0,
        bulk: &Bulk,
        dci: u32,
        pointer: u64,
        publish: impl FnOnce(),
    ) -> Result<Ended, &'static str>;
    fn repair(&mut self, bulk: &Bulk, how: u64) -> Result<(), &'static str>;
    fn pause(&self, ms: u64);
}

/// [`Bus::repair`]: Bulk-Only Mass Storage Reset. Any other value is what the endpoint's dequeue
/// pointer is to become after a STALL, its cycle bit included, and [`OUT`] for the OUT endpoint.
const RESET: u64 = 1 << 2;
const OUT: u64 = 1 << 1;

/// Do what a disk asked for with [`Bus::repair`].
pub(super) fn repair(
    io: &EventRegisters<'_>,
    rings: &mut Rings,
    ports: &mut RootPorts,
    slot: &mut ActiveSlot,
    how: u64,
) -> Result<(), &'static str> {
    let bulk = slot.storage.ok_or("not a storage device")?;
    let endpoint = slot.endpoint;
    let mut request = |rings: &mut Rings, ports: &mut RootPorts, setup| {
        endpoint
            .control(io, rings, ports, &mut slot.transfer, setup, &mut [])
            .map(|done| done.is_some())
    };
    if how == RESET {
        report(format_args!("xhci-driver: USB storage reset recovery\n"));
        // BOT 5.3.4.
        let setup = 0xff21 | (u64::from(bulk.info.interface) << 32);
        return request(rings, ports, setup)?
            .then_some(())
            .ok_or("mass storage reset stalled");
    }
    let (dci, address) = if how & OUT != 0 {
        (bulk.out_dci, bulk.info.bulk_out)
    } else {
        (bulk.in_dci, bulk.info.bulk_in)
    };
    if endpoint.endpoint_state(dci) == ENDPOINT_HALTED {
        for (command, parameter) in [(RESET_ENDPOINT, 0), (SET_DEQUEUE, how & !OUT)] {
            let control = (endpoint.slot << 24) | (dci << 16) | (command << 10);
            if rings.issue(io, ports, endpoint.doorbell, parameter, control, None)? != endpoint.slot
            {
                return Err("wrong slot during bulk recovery");
            }
        }
    }
    // CLEAR_FEATURE(ENDPOINT_HALT) (BOT 6.7.2).
    request(rings, ports, 0x0102 | (u64::from(address) << 32))?
        .then_some(())
        .ok_or("CLEAR_FEATURE(ENDPOINT_HALT) stalled")
}

/// The disk is the only device in use, and its thread owns the controller.
pub(in crate::target) struct Alone<'a> {
    io: &'a EventRegisters<'a>,
    rings: &'a mut Rings,
    ports: &'a mut RootPorts,
    slot: &'a mut ActiveSlot,
}

impl<'a> Alone<'a> {
    pub(in crate::target) fn open(
        io: &'a EventRegisters<'a>,
        rings: &'a mut Rings,
        ports: &'a mut RootPorts,
        slot: &'a mut ActiveSlot,
    ) -> Result<UsbDisk<Self>, &'static str> {
        let bulk = slot.storage.ok_or("not a storage device")?;
        let device = slot.endpoint;
        let bus = Self {
            io,
            rings,
            ports,
            slot,
        };
        UsbDisk::open(bus, device, bulk)
    }
}

impl Bus for Alone<'_> {
    fn transfer(
        &mut self,
        device: &Endpoint0,
        _: &Bulk,
        dci: u32,
        pointer: u64,
        publish: impl FnOnce(),
    ) -> Result<Ended, &'static str> {
        publish();
        self.io
            .regs
            .write(device.doorbell + u64::from(device.slot) * 4, dci);
        let end = libtoren::clock_get()
            .map_err(|_| "clock")?
            .saturating_add(TRANSFER_TIMEOUT_NS);
        loop {
            let Some(event) = self.rings.next_event(self.io, end)? else {
                return Err("USB storage transfer timed out");
            };
            if event.kind == PORT_STATUS_CHANGE {
                self.ports.advance(self.io.regs, event.port()?, true)?;
                continue;
            }
            if event.kind != TRANSFER_EVENT
                || event.slot != device.slot
                || event.endpoint != dci
                || event.pointer != pointer
            {
                report(format_args!(
                    "xhci-driver: USB storage ignoring event type={} slot={} endpoint={} code={}\n",
                    event.kind, event.slot, event.endpoint, event.code
                ));
                continue;
            }
            return Ok(Ended {
                code: event.code,
                residual: event.residual,
            });
        }
    }

    fn repair(&mut self, _: &Bulk, how: u64) -> Result<(), &'static str> {
        repair(self.io, self.rings, self.ports, self.slot, how)
    }

    fn pause(&self, ms: u64) {
        let Ok(now) = libtoren::clock_get() else {
            return;
        };
        let end = now.saturating_add(ms * 1_000_000);
        while libtoren::clock_get().is_ok_and(|t| t < end) {
            let _ = libtoren::yield_now();
        }
    }
}

/// The storage device as a disk for the disk service.
pub(in crate::target) struct UsbDisk<B> {
    bus: B,
    device: Endpoint0,
    bulk: Bulk,
    out: Cursor,
    input: Cursor,
    tag: u32,
    blocks: u64,
    block_size: u32,
    model: [u8; 40],
    model_len: usize,
    /// The device may still use the buffers, so nothing more is sent to it.
    failed: bool,
    /// The last read failed because the disk cannot read some of the blocks.
    unreadable: bool,
}

/// The address of `offset` in the DMA window, for a range that this process mapped.
pub(super) fn dma_pointer(offset: u64) -> *mut u8 {
    (libtoren::window(DMA_VA) + offset) as *mut u8
}

/// Raw byte copies between DMA memory and other memory: no references are formed to memory
/// the device writes.
fn copy_from_dma(offset: u64, to: *mut u8, len: usize) {
    fence(Ordering::Acquire);
    // SAFETY: `offset..offset + len` lies in a storage DMA range this process mapped; the
    // device finished with it (its transfer event was consumed). The caller owns `to`.
    unsafe { core::ptr::copy_nonoverlapping(dma_pointer(offset).cast_const(), to, len) };
}

fn copy_to_dma(from: *const u8, offset: u64, len: usize) {
    // SAFETY: as `copy_from_dma`; no transfer uses the range now.
    unsafe { core::ptr::copy_nonoverlapping(from, dma_pointer(offset), len) };
    fence(Ordering::SeqCst);
}

impl<B: Bus> UsbDisk<B> {
    /// Check the device as Linux's usb-storage does at probe: INQUIRY, wait until the unit is
    /// ready, READ CAPACITY.
    pub(super) fn open(bus: B, device: Endpoint0, bulk: Bulk) -> Result<Self, &'static str> {
        let mut disk = Self {
            bus,
            device,
            bulk,
            out: Cursor::new(),
            input: Cursor::new(),
            tag: 0,
            blocks: 0,
            block_size: 0,
            model: [0; 40],
            model_len: 0,
            failed: false,
            unreadable: false,
        };
        let mut inquiry = [0u8; bot::INQUIRY_SIZE];
        if disk.command(&bot::inquiry())? == Status::Passed(0) {
            copy_from_dma(STORAGE_DATA_OFFSET, inquiry.as_mut_ptr(), inquiry.len());
            disk.model_len = bot::model(&inquiry, &mut disk.model);
        }
        let mut ready = false;
        // A hard disk needs time to spin up.
        for _ in 0..75 {
            match disk.command(&bot::test_unit_ready())? {
                Status::Passed(_) => {
                    ready = true;
                    break;
                }
                _ => {
                    disk.sense()?;
                    disk.bus.pause(200);
                }
            }
        }
        if !ready {
            return Err("USB storage unit not ready");
        }
        let mut capacity = None;
        for _ in 0..3 {
            if let Status::Passed(0) = disk.command(&bot::read_capacity())? {
                let mut bytes = [0u8; bot::CAPACITY_SIZE];
                copy_from_dma(STORAGE_DATA_OFFSET, bytes.as_mut_ptr(), bytes.len());
                capacity = match bot::capacity(&bytes) {
                    Capacity::Fits(blocks, size) => Some((blocks, size)),
                    Capacity::Longer => disk.long_capacity()?,
                    Capacity::Unusable => None,
                };
                break;
            }
            disk.sense()?;
        }
        let (blocks, size) = capacity.ok_or("USB storage capacity unusable")?;
        disk.blocks = blocks;
        disk.block_size = size;
        report(format_args!(
            "xhci-driver: USB storage \"{}\" {} MiB ({blocks} blocks of {size} B)\n",
            disk.name(),
            disk.mebibytes(),
        ));
        Ok(disk)
    }

    pub(super) fn name(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("")
    }

    fn long_capacity(&mut self) -> Result<Option<(u64, u32)>, &'static str> {
        if self.command(&bot::read_long_capacity())? != Status::Passed(0) {
            self.sense()?;
            return Ok(None);
        }
        let mut bytes = [0u8; bot::LONG_CAPACITY_SIZE];
        copy_from_dma(STORAGE_DATA_OFFSET, bytes.as_mut_ptr(), bytes.len());
        Ok(bot::long_capacity(&bytes))
    }

    /// The disk's first `into.len()` bytes, at most [`DATA_BYTES`]: what a smaller disk lacks is 0.
    pub(super) fn head(&mut self, into: &mut [u8]) -> Result<(), &'static str> {
        into.fill(0);
        let size = u64::from(self.block_size);
        let blocks = (into.len() as u64 / size)
            .min(self.per_command())
            .min(self.blocks);
        self.read_write(false, 0, blocks as u32)?;
        copy_from_dma(
            STORAGE_DATA_OFFSET,
            into.as_mut_ptr(),
            (blocks * size) as usize,
        );
        Ok(())
    }

    pub(super) fn block_size(&self) -> usize {
        self.block_size as usize
    }

    pub(super) fn mebibytes(&self) -> u64 {
        (self.blocks * u64::from(self.block_size)) >> 20
    }

    /// REQUEST SENSE after a failed command: (key, ASC, ASCQ), logged.
    fn sense(&mut self) -> Result<(u8, u8, u8), &'static str> {
        if self.command(&bot::request_sense())? != Status::Passed(0) {
            return Ok((0, 0, 0));
        }
        let mut bytes = [0u8; bot::SENSE_SIZE];
        copy_from_dma(STORAGE_DATA_OFFSET, bytes.as_mut_ptr(), bytes.len());
        let sense = bot::sense(&bytes);
        if !matches!(sense.0, bot::NOT_READY | bot::UNIT_ATTENTION) {
            report(format_args!(
                "xhci-driver: USB storage sense key={:#x} asc={:#04x} ascq={:#04x}\n",
                sense.0, sense.1, sense.2
            ));
        }
        Ok(sense)
    }

    /// The offset of `ring` in this disk's page: in our window, and for the device.
    fn page(&self) -> (u64, u64) {
        let page = u64::from(self.bulk.number) * super::super::PAGE;
        (STORAGE_DMA_OFFSET + page, self.device.storage_dma + page)
    }

    fn ring(&mut self, out: bool) -> (u32, u64, &mut Cursor) {
        if out {
            (self.bulk.out_dci, OUT_RING, &mut self.out)
        } else {
            (self.bulk.in_dci, IN_RING, &mut self.input)
        }
    }

    /// One Normal TRB on a bulk endpoint: the residue, or `None` after a STALL.
    fn transfer(&mut self, out: bool, address: u64, len: u32) -> Result<Option<u32>, &'static str> {
        let (window, device) = self.page();
        let (dci, ring, cursor) = self.ring(out);
        let trb = window + ring + cursor.index * TRB_SIZE;
        let pointer = device + ring + cursor.index * TRB_SIZE;
        dma_write_pair(trb, address);
        dma_write(trb + 8, len);
        if cursor.index + 1 == RING_SLOTS {
            let link = window + ring + RING_SLOTS * TRB_SIZE;
            dma_write_pair(link, device + ring);
            dma_write(link + 8, 0);
            dma_write(link + 12, (LINK << 10) | TOGGLE_CYCLE | cursor.cycle);
        }
        let cycle = cursor.cycle;
        cursor.advance(RING_SLOTS);
        let publish = || {
            fence(Ordering::Release);
            dma_write(trb + 12, (NORMAL << 10) | IOC | cycle);
            fence(Ordering::SeqCst);
        };
        let ended = self
            .bus
            .transfer(&self.device, &self.bulk, dci, pointer, publish)
            .inspect_err(|_| self.failed = true)?;
        match ended.code {
            SUCCESS | SHORT_PACKET => Ok(Some(ended.residual)),
            STALL => Ok(None),
            code => {
                report(format_args!(
                    "xhci-driver: USB storage transfer failed endpoint={dci} code={code} residual={}\n",
                    ended.residual
                ));
                self.failed = true;
                Err("USB storage transfer failed")
            }
        }
    }

    /// After a STALL: the endpoint goes on past the stalled TRB.
    fn clear_stall(&mut self, out: bool) -> Result<(), &'static str> {
        let (_, device) = self.page();
        let (_, ring, cursor) = self.ring(out);
        let next = (device + ring + cursor.index * TRB_SIZE) | u64::from(cursor.cycle);
        let how = if out { next | OUT } else { next };
        self.repair(how)
    }

    fn repair(&mut self, how: u64) -> Result<(), &'static str> {
        self.bus
            .repair(&self.bulk, how)
            .inspect_err(|_| self.failed = true)
    }

    /// Reset recovery (BOT 5.3.4): Bulk-Only Mass Storage Reset, then both endpoints cleared.
    fn reset_recovery(&mut self) -> Result<(), &'static str> {
        self.repair(RESET)?;
        self.clear_stall(false)?;
        self.clear_stall(true)
    }

    /// One SCSI command through CBW, data and CSW. Data is in the storage data range.
    fn command(&mut self, cmd: &bot::Command) -> Result<Status, &'static str> {
        if self.failed {
            return Err("USB storage failed earlier");
        }
        self.tag = self.tag.wrapping_add(1);
        let wrapper = bot::cbw(self.tag, cmd);
        let (window, base) = self.page();
        copy_to_dma(wrapper.as_ptr(), window + CBW, wrapper.len());
        if self
            .transfer(true, base + CBW, bot::CBW_SIZE as u32)?
            .is_none()
        {
            self.reset_recovery()?;
            return Err("CBW stalled");
        }
        if cmd.transfer > 0 {
            let data = self.device.storage_data;
            if self.transfer(!cmd.data_in, data, cmd.transfer)?.is_none() {
                self.clear_stall(!cmd.data_in)?;
            }
        }
        let mut status = None;
        for _ in 0..2 {
            if self
                .transfer(false, base + CSW, bot::CSW_SIZE as u32)?
                .is_some()
            {
                let mut bytes = [0u8; bot::CSW_SIZE];
                copy_from_dma(window + CSW, bytes.as_mut_ptr(), bytes.len());
                status = Some(bot::csw(&bytes, self.tag));
                break;
            }
            self.clear_stall(false)?;
        }
        match status {
            Some(Status::PhaseError) | None => {
                self.reset_recovery()?;
                Err("USB storage phase error")
            }
            Some(status) => Ok(status),
        }
    }

    /// READ(10) or WRITE(10) of up to one data range, retried once after a sense.
    fn read_write(&mut self, write: bool, lba: u64, count: u32) -> Result<(), &'static str> {
        let cmd = bot::read_write(write, lba, count, self.block_size).ok_or("request too long")?;
        for _ in 0..2 {
            // Only what the last try said counts.
            self.unreadable = false;
            if self.command(&cmd)? == Status::Passed(0) {
                return Ok(());
            }
            match self.sense()?.0 {
                bot::DATA_PROTECT => return Err("USB storage is write-protected"),
                key => self.unreadable = !write && key == bot::MEDIUM_ERROR,
            }
        }
        Err(if write {
            "USB storage write failed"
        } else {
            "USB storage read failed"
        })
    }

    fn per_command(&self) -> u64 {
        DATA_BYTES / u64::from(self.block_size)
    }
}

impl<B: Bus> crate::serve::Disk for UsbDisk<B> {
    fn sector_size(&self) -> u64 {
        u64::from(self.block_size)
    }

    fn sectors(&self) -> u64 {
        self.blocks
    }

    fn is_read_only(&self) -> bool {
        false
    }

    fn can_flush(&self) -> bool {
        true
    }

    fn auto_format(&self) -> bool {
        false
    }

    fn most(&self) -> u64 {
        DATA_BYTES
    }

    fn model(&self) -> &str {
        self.name()
    }

    unsafe fn read_raw(
        &mut self,
        sector: u64,
        count: u64,
        to: *mut u8,
    ) -> Result<(), &'static str> {
        let size = u64::from(self.block_size);
        let mut done = 0;
        while done < count {
            let part = (count - done).min(self.per_command());
            let lba = sector.checked_add(done).ok_or("request beyond disk end")?;
            if lba.checked_add(part).is_none_or(|end| end > self.blocks) {
                return Err("request beyond disk end");
            }
            self.read_write(false, lba, part as u32)?;
            // The caller guarantees `to..to + count * size`.
            copy_from_dma(
                STORAGE_DATA_OFFSET,
                to.wrapping_add((done * size) as usize),
                (part * size) as usize,
            );
            done += part;
        }
        Ok(())
    }

    unsafe fn write_raw(
        &mut self,
        sector: u64,
        count: u64,
        from: *const u8,
    ) -> Result<(), &'static str> {
        let size = u64::from(self.block_size);
        let mut done = 0;
        while done < count {
            let part = (count - done).min(self.per_command());
            let lba = sector.checked_add(done).ok_or("request beyond disk end")?;
            if lba.checked_add(part).is_none_or(|end| end > self.blocks) {
                return Err("request beyond disk end");
            }
            copy_to_dma(
                from.wrapping_add((done * size) as usize),
                STORAGE_DATA_OFFSET,
                (part * size) as usize,
            );
            self.read_write(true, lba, part as u32)?;
            done += part;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        // Many sticks have no cache command; a failure is only logged (by `sense`).
        if self.command(&bot::synchronize_cache())? != Status::Passed(0) {
            self.sense()?;
        }
        Ok(())
    }

    fn goes_on(&mut self) -> bool {
        core::mem::take(&mut self.unreadable) && !self.failed
    }

    fn fail(&self) {}
}
