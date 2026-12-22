// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB mass storage (the `storage` mode, docs/HWTEST.md): one Bulk-Only Transport device with
//! SCSI commands (`crate::bot`), served as a disk over the `disk` endpoint
//! (`../../../disk-serve.rs`). Its bulk rings, CBW and CSW live in one DMA page
//! (`STORAGE_DMA_OFFSET`), its data in one naturally aligned 64 KiB DMA range
//! (`STORAGE_DATA_OFFSET`), so one Normal TRB carries a whole transfer. One command at a time;
//! after a device error the disk fails closed.

use super::super::{
    DMA_VA, EventRegisters, LINK, PORT_STATUS_CHANGE, Rings, RootPorts, STORAGE_DATA_OFFSET,
    STORAGE_DMA_OFFSET, SUCCESS, TOGGLE_CYCLE, TRB_SIZE, dma_read, dma_write, dma_write_pair,
    report,
};
use super::{
    ActiveSlot, CONFIGURE_ENDPOINT, Endpoint0, INPUT, IOC, NORMAL, OUTPUT, RESET_ENDPOINT,
    SET_CONFIGURATION, SET_DEQUEUE, SHORT_PACKET, STALL, TRANSFER_EVENT,
};
use crate::bot::{self, Status};
use crate::descriptor::BulkOnly;
use crate::layout::Cursor;
use core::sync::atomic::{Ordering, fence};

/// TRBs per bulk ring, the last one the Link TRB.
const RING_ENTRIES: u64 = 16;
const RING_SLOTS: u64 = RING_ENTRIES - 1;
const OUT_RING: u64 = 0;
const IN_RING: u64 = RING_ENTRIES * TRB_SIZE;
const CBW: u64 = 2 * RING_ENTRIES * TRB_SIZE;
const CSW: u64 = CBW + 64;
const _: () = assert!(CSW + 64 <= super::super::PAGE);
pub(in crate::target) const DATA_BYTES: u64 = 64 * 1024;
/// A bulk transfer, a stick's slow first write included, never takes longer.
const TRANSFER_TIMEOUT_NS: u64 = 20_000_000_000;
const BULK_OUT: u32 = 2;
const BULK_IN: u32 = 6;
const ENDPOINT_HALTED: u32 = 2;

/// The configured bulk endpoints of a storage device.
pub(in crate::target) struct Bulk {
    info: BulkOnly,
    out_dci: u32,
    in_dci: u32,
    out: Cursor,
    input: Cursor,
}

impl Endpoint0 {
    /// Add the bulk endpoints to the slot, then SET_CONFIGURATION (`value`). The storage
    /// rings are zeroed first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn configure_bulk(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: &mut Cursor,
        value: u8,
        info: BulkOnly,
    ) -> Result<Bulk, &'static str> {
        let input = self.offset + INPUT;
        let slot_context = input + self.context_size;
        for offset in (input..input + 33 * self.context_size).step_by(4) {
            dma_write(offset, 0);
        }
        for offset in (STORAGE_DMA_OFFSET..STORAGE_DMA_OFFSET + super::super::PAGE).step_by(4) {
            dma_write(offset, 0);
        }
        let out_dci = u32::from(info.bulk_out & 15) * 2;
        let in_dci = u32::from(info.bulk_in & 15) * 2 + 1;
        for (dci, ring, packet, kind) in [
            (out_dci, OUT_RING, info.out_packet, BULK_OUT),
            (in_dci, IN_RING, info.in_packet, BULK_IN),
        ] {
            let ctx = slot_context + u64::from(dci) * self.context_size;
            dma_write(ctx + 4, (u32::from(packet) << 16) | (kind << 3) | (3 << 1));
            dma_write_pair(ctx + 8, (self.storage_dma + ring) | 1);
            dma_write(ctx + 16, 3072); // Average TRB length (xHCI 4.14.1.1: 3 KiB for bulk).
        }
        let last = out_dci.max(in_dci);
        dma_write(input + 4, 1 | (1 << out_dci) | (1 << in_dci));
        self.write_slot_context(slot_context, last, None);
        if rings.issue(
            io,
            ports,
            self.doorbell,
            self.dma + INPUT,
            (CONFIGURE_ENDPOINT << 10) | (self.slot << 24),
            None,
        )? != self.slot
        {
            return Err("configure completion for wrong slot");
        }
        self.control(
            io,
            rings,
            ports,
            transfer,
            SET_CONFIGURATION | (u64::from(value) << 16),
            &mut [],
        )?
        .ok_or("SET_CONFIGURATION stalled")?;
        for dci in [out_dci, in_dci] {
            if self.endpoint_state(dci) != 1 {
                return Err("bulk endpoint not running");
            }
        }
        report(format_args!(
            "xhci-driver: {} USB mass storage interface={} bulk in={:#04x}/{} out={:#04x}/{}\n",
            self.location,
            info.interface,
            info.bulk_in,
            info.in_packet,
            info.bulk_out,
            info.out_packet,
        ));
        Ok(Bulk {
            info,
            out_dci,
            in_dci,
            out: Cursor::new(),
            input: Cursor::new(),
        })
    }

    fn endpoint_state(&self, dci: u32) -> u32 {
        dma_read(self.offset + OUTPUT + u64::from(dci) * self.context_size) & 7
    }
}

/// The storage device as a disk for the disk service.
pub(in crate::target) struct UsbDisk<'a> {
    io: &'a EventRegisters<'a>,
    rings: &'a mut Rings,
    ports: &'a mut RootPorts,
    slot: &'a mut ActiveSlot,
    bulk: Bulk,
    tag: u32,
    blocks: u64,
    block_size: u32,
    model: [u8; 40],
    model_len: usize,
    failed: bool,
}

/// Raw byte copies between DMA memory and other memory: no references are formed to memory
/// the device writes.
fn copy_from_dma(offset: u64, to: *mut u8, len: usize) {
    fence(Ordering::Acquire);
    // SAFETY: `offset..offset + len` lies in a storage DMA range this process mapped; the
    // device finished with it (its transfer event was consumed). The caller owns `to`.
    unsafe {
        core::ptr::copy_nonoverlapping((libtoren::window(DMA_VA) + offset) as *const u8, to, len)
    };
}

fn copy_to_dma(from: *const u8, offset: u64, len: usize) {
    // SAFETY: as `copy_from_dma`; no transfer uses the range now.
    unsafe {
        core::ptr::copy_nonoverlapping(from, (libtoren::window(DMA_VA) + offset) as *mut u8, len)
    };
    fence(Ordering::SeqCst);
}

fn pause_ms(ms: u64) {
    let Ok(now) = libtoren::clock_get() else {
        return;
    };
    let end = now.saturating_add(ms * 1_000_000);
    while libtoren::clock_get().is_ok_and(|t| t < end) {
        let _ = libtoren::yield_now();
    }
}

impl<'a> UsbDisk<'a> {
    /// Check the device as Linux's usb-storage does at probe: INQUIRY, wait until the unit is
    /// ready, READ CAPACITY.
    pub(in crate::target) fn open(
        io: &'a EventRegisters<'a>,
        rings: &'a mut Rings,
        ports: &'a mut RootPorts,
        slot: &'a mut ActiveSlot,
    ) -> Result<Self, &'static str> {
        let bulk = slot.storage.take().ok_or("not a storage device")?;
        let mut disk = Self {
            io,
            rings,
            ports,
            slot,
            bulk,
            tag: 0,
            blocks: 0,
            block_size: 0,
            model: [0; 40],
            model_len: 0,
            failed: false,
        };
        let mut inquiry = [0u8; bot::INQUIRY_SIZE];
        if disk.command(&bot::inquiry())? == Status::Passed(0) {
            copy_from_dma(STORAGE_DATA_OFFSET, inquiry.as_mut_ptr(), inquiry.len());
            disk.model_len = bot::model(&inquiry, &mut disk.model);
        }
        let mut ready = false;
        for _ in 0..25 {
            match disk.command(&bot::test_unit_ready())? {
                Status::Passed(_) => {
                    ready = true;
                    break;
                }
                _ => {
                    disk.sense()?;
                    pause_ms(200);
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
                capacity = bot::capacity(&bytes);
                break;
            }
            disk.sense()?;
        }
        let (blocks, size) = capacity.ok_or("USB storage capacity unusable")?;
        disk.blocks = blocks;
        disk.block_size = size;
        report(format_args!(
            "xhci-driver: USB storage \"{}\" {} MiB ({blocks} blocks of {size} B)\n",
            core::str::from_utf8(&disk.model[..disk.model_len]).unwrap_or(""),
            (blocks * u64::from(size)) >> 20,
        ));
        Ok(disk)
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

    /// One Normal TRB on bulk endpoint `dci`: the residue, or `None` after a STALL.
    fn transfer(&mut self, dci: u32, address: u64, len: u32) -> Result<Option<u32>, &'static str> {
        let ring = if dci == self.bulk.out_dci {
            OUT_RING
        } else {
            IN_RING
        };
        let cursor = if dci == self.bulk.out_dci {
            &mut self.bulk.out
        } else {
            &mut self.bulk.input
        };
        let endpoint = self.slot.endpoint;
        let trb = STORAGE_DMA_OFFSET + ring + cursor.index * TRB_SIZE;
        let pointer = endpoint.storage_dma + ring + cursor.index * TRB_SIZE;
        dma_write_pair(trb, address);
        dma_write(trb + 8, len);
        if cursor.index + 1 == RING_SLOTS {
            let link = STORAGE_DMA_OFFSET + ring + RING_SLOTS * TRB_SIZE;
            dma_write_pair(link, endpoint.storage_dma + ring);
            dma_write(link + 8, 0);
            dma_write(link + 12, (LINK << 10) | TOGGLE_CYCLE | cursor.cycle);
        }
        fence(Ordering::Release);
        dma_write(trb + 12, (NORMAL << 10) | IOC | cursor.cycle);
        cursor.advance(RING_SLOTS);
        fence(Ordering::SeqCst);
        self.io
            .regs
            .write(endpoint.doorbell + u64::from(endpoint.slot) * 4, dci);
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
                || event.slot != endpoint.slot
                || event.endpoint != dci
                || event.pointer != pointer
            {
                report(format_args!(
                    "xhci-driver: USB storage ignoring event type={} slot={} endpoint={} code={}\n",
                    event.kind, event.slot, event.endpoint, event.code
                ));
                continue;
            }
            return match event.code {
                SUCCESS | SHORT_PACKET => Ok(Some(event.residual)),
                STALL => Ok(None),
                code => {
                    report(format_args!(
                        "xhci-driver: USB storage transfer failed endpoint={dci} code={code} residual={}\n",
                        event.residual
                    ));
                    Err("USB storage transfer failed")
                }
            };
        }
    }

    /// After a STALL: Reset Endpoint and move its dequeue pointer past the stalled TRB, then
    /// CLEAR_FEATURE(ENDPOINT_HALT) on the device (BOT 6.7.2).
    fn clear_stall(&mut self, dci: u32) -> Result<(), &'static str> {
        let endpoint = self.slot.endpoint;
        if endpoint.endpoint_state(dci) == ENDPOINT_HALTED {
            let (ring, cursor) = if dci == self.bulk.out_dci {
                (OUT_RING, &self.bulk.out)
            } else {
                (IN_RING, &self.bulk.input)
            };
            let next =
                (endpoint.storage_dma + ring + cursor.index * TRB_SIZE) | u64::from(cursor.cycle);
            for (command, parameter) in [(RESET_ENDPOINT, 0), (SET_DEQUEUE, next)] {
                if self.rings.issue(
                    self.io,
                    self.ports,
                    endpoint.doorbell,
                    parameter,
                    (endpoint.slot << 24) | (dci << 16) | (command << 10),
                    None,
                )? != endpoint.slot
                {
                    return Err("wrong slot during bulk recovery");
                }
            }
        }
        let address = if dci == self.bulk.out_dci {
            self.bulk.info.bulk_out
        } else {
            self.bulk.info.bulk_in
        };
        endpoint
            .control(
                self.io,
                self.rings,
                self.ports,
                &mut self.slot.transfer,
                0x0102 | (u64::from(address) << 32),
                &mut [],
            )?
            .ok_or("CLEAR_FEATURE(ENDPOINT_HALT) stalled")?;
        Ok(())
    }

    /// Reset recovery (BOT 5.3.4): Bulk-Only Mass Storage Reset, then both endpoints cleared.
    fn reset_recovery(&mut self) -> Result<(), &'static str> {
        report(format_args!("xhci-driver: USB storage reset recovery\n"));
        let endpoint = self.slot.endpoint;
        endpoint
            .control(
                self.io,
                self.rings,
                self.ports,
                &mut self.slot.transfer,
                0xff21 | (u64::from(self.bulk.info.interface) << 32),
                &mut [],
            )?
            .ok_or("mass storage reset stalled")?;
        let (input, output) = (self.bulk.in_dci, self.bulk.out_dci);
        self.clear_stall(input)?;
        self.clear_stall(output)
    }

    /// One SCSI command through CBW, data and CSW. Data is in the storage data range.
    fn command(&mut self, cmd: &bot::Command) -> Result<Status, &'static str> {
        if self.failed {
            return Err("USB storage failed earlier");
        }
        self.tag = self.tag.wrapping_add(1);
        let wrapper = bot::cbw(self.tag, cmd);
        copy_to_dma(wrapper.as_ptr(), STORAGE_DMA_OFFSET + CBW, wrapper.len());
        let base = self.slot.endpoint.storage_dma;
        let (input, output) = (self.bulk.in_dci, self.bulk.out_dci);
        if self
            .transfer(output, base + CBW, bot::CBW_SIZE as u32)?
            .is_none()
        {
            self.reset_recovery()?;
            return Err("CBW stalled");
        }
        if cmd.transfer > 0 {
            let dci = if cmd.data_in { input } else { output };
            let data = self.slot.endpoint.storage_data;
            if self.transfer(dci, data, cmd.transfer)?.is_none() {
                self.clear_stall(dci)?;
            }
        }
        let mut status = None;
        for _ in 0..2 {
            if self
                .transfer(input, base + CSW, bot::CSW_SIZE as u32)?
                .is_some()
            {
                let mut bytes = [0u8; bot::CSW_SIZE];
                copy_from_dma(STORAGE_DMA_OFFSET + CSW, bytes.as_mut_ptr(), bytes.len());
                status = Some(bot::csw(&bytes, self.tag));
                break;
            }
            self.clear_stall(input)?;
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
        let cmd =
            bot::read_write(write, lba, count, self.block_size).ok_or("request beyond 2 TiB")?;
        for _ in 0..2 {
            if self.command(&cmd)? == Status::Passed(0) {
                return Ok(());
            }
            if self.sense()?.0 == bot::DATA_PROTECT {
                return Err("USB storage is write-protected");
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

impl crate::serve::Disk for UsbDisk<'_> {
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

    fn model(&self) -> &str {
        core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("")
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

    fn fail(&self) {}
}
