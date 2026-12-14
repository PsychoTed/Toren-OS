// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{
    DCBAA, Event, EventRegisters, PAGE, Rings, RootPorts, SUCCESS, TRB_SIZE, deadline, dma_read,
    dma_write, dma_write_pair, report,
};
use crate::descriptor::{DEVICE_DESCRIPTOR_SIZE, device_ids, ep0_max_packet};
use crate::ports::PortState;
use core::sync::atomic::{Ordering, fence};

pub(super) const DMA_OFFSET: u64 = 0x40_0000;
pub(super) const DMA_PAGES: u32 = 2;
const INPUT: u64 = 0;
const OUTPUT: u64 = PAGE;
const TRANSFER_RING: u64 = 2304;
const DATA: u64 = 2560;
const _: () = assert!(33 * 64 <= TRANSFER_RING && TRANSFER_RING + 6 * TRB_SIZE <= DATA);
const _: () = assert!(DATA + DEVICE_DESCRIPTOR_SIZE as u64 <= OUTPUT && 32 * 64 <= PAGE);

const ENABLE_SLOT: u32 = 9;
const DISABLE_SLOT: u32 = 10;
const ADDRESS_DEVICE: u32 = 11;
const EVALUATE_CONTEXT: u32 = 13;
const TRANSFER_EVENT: u32 = 32;
const SETUP_STAGE: u32 = 2;
const DATA_STAGE: u32 = 3;
const STATUS_STAGE: u32 = 4;
const IOC: u32 = 1 << 5;
const IDT: u32 = 1 << 6;
const ISP: u32 = 1 << 2;
const IN: u32 = 1 << 16;
const EP0: u32 = 1;

pub(super) fn is_retiring_transfer(event: &Event, first: u64) -> bool {
    event.kind == TRANSFER_EVENT
        && event.slot == 1
        && event.endpoint == EP0
        && (first..first + 6 * TRB_SIZE).contains(&event.pointer)
        && event.pointer.is_multiple_of(TRB_SIZE)
}

pub(super) struct Endpoint0 {
    pub dma: u64,
    pub doorbell: u64,
    pub context_size: u64,
}

impl Endpoint0 {
    pub(super) fn enumerate(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        port: u64,
        speed: u32,
    ) -> Result<(), &'static str> {
        let protocol = ports.protocols[port as usize - 1];
        let Some(initial) = ep0_max_packet(protocol.major, speed, None) else {
            report(format_args!(
                "xhci-driver: root port {port} skipped: unsupported EP0 speed\n"
            ));
            return Ok(());
        };
        let slot = rings.issue(
            io,
            ports,
            self.doorbell,
            0,
            (ENABLE_SLOT << 10) | (u32::from(protocol.slot_type) << 16),
            None,
        )?;
        // CONFIG.MaxSlotsEn is one. No other output context is installed.
        if slot != 1 {
            return Err("invalid enabled slot");
        }

        // A previous device's slot was disabled before reaching this point.
        for offset in (DMA_OFFSET..DMA_OFFSET + u64::from(DMA_PAGES) * PAGE).step_by(4) {
            dma_write(offset, 0);
        }
        dma_write_pair(DCBAA + 8, self.dma + OUTPUT);
        let input = DMA_OFFSET + INPUT;
        let slot_context = input + self.context_size;
        let endpoint = slot_context + self.context_size;
        dma_write(input + 4, 0b11); // Add slot and EP0.
        dma_write(slot_context, (1 << 27) | (speed << 20)); // One context entry after the slot.
        dma_write(slot_context + 4, (port as u32) << 16);
        dma_write(endpoint + 4, (initial << 16) | (4 << 3) | (3 << 1)); // Control, CErr=3.
        dma_write_pair(endpoint + 8, (self.dma + TRANSFER_RING) | 1);
        dma_write(endpoint + 16, 8); // Average TRB length.

        let result = (|| {
            let status = ports.advance(io.regs, port as usize, false)?;
            if !matches!(ports.states[port as usize - 1], PortState::Ready)
                || (status >> 10) & 0x0f != speed
            {
                return Err("device changed before addressing");
            }
            if rings.issue(
                io,
                ports,
                self.doorbell,
                self.dma + INPUT,
                (ADDRESS_DEVICE << 10) | (slot << 24),
                None,
            )? != slot
            {
                return Err("address completion for wrong slot");
            }
            let prefix = self.read_descriptor(io, rings, ports, 0, 8)?;
            if prefix[0] != DEVICE_DESCRIPTOR_SIZE as u8 || prefix[1] != 1 {
                return Err("invalid device descriptor header");
            }
            let packet = ep0_max_packet(protocol.major, speed, Some(prefix[7]))
                .ok_or("invalid EP0 packet size")?;
            if packet != initial {
                dma_write(input + 4, 0b10); // Evaluate EP0 only.
                dma_write(endpoint + 4, (packet << 16) | (4 << 3) | (3 << 1));
                if rings.issue(
                    io,
                    ports,
                    self.doorbell,
                    self.dma + INPUT,
                    (EVALUATE_CONTEXT << 10) | (slot << 24),
                    None,
                )? != slot
                {
                    return Err("evaluate completion for wrong slot");
                }
            }
            let descriptor = self.read_descriptor(io, rings, ports, 1, DEVICE_DESCRIPTOR_SIZE)?;
            if descriptor[..8] != prefix[..8] {
                return Err("device descriptor changed between reads");
            }
            let (vid, pid) = device_ids(&descriptor).ok_or("invalid device descriptor")?;
            report(format_args!(
                "xhci-driver: root port {port} device descriptor vid={vid:04x} pid={pid:04x}\n"
            ));
            Ok(())
        })();

        if let Err(error) = result {
            report(format_args!(
                "xhci-driver: root port {port} enumeration failed: {error}\n"
            ));
        }

        // Even a failed control transfer can leave an addressed device and
        // live DMA pointers. Disable the slot before clearing or reusing it.
        if rings.issue(
            io,
            ports,
            self.doorbell,
            0,
            (DISABLE_SLOT << 10) | (slot << 24),
            Some(self.dma + TRANSFER_RING),
        )? != slot
        {
            return Err("disable completion for wrong slot");
        }
        dma_write_pair(DCBAA + 8, 0);
        Ok(())
    }

    fn read_descriptor(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: u64,
        length: usize,
    ) -> Result<[u8; DEVICE_DESCRIPTOR_SIZE], &'static str> {
        let setup = TRANSFER_RING + transfer * 3 * TRB_SIZE;
        let data = setup + TRB_SIZE;
        let status = data + TRB_SIZE;
        let buffer = self.dma + DATA;
        for offset in (DATA..DATA + DEVICE_DESCRIPTOR_SIZE as u64).step_by(4) {
            dma_write(DMA_OFFSET + offset, 0);
        }
        dma_write_pair(DMA_OFFSET + data, buffer);
        dma_write(DMA_OFFSET + data + 8, length as u32);
        dma_write(DMA_OFFSET + data + 12, (DATA_STAGE << 10) | IN | ISP | 1);
        dma_write(DMA_OFFSET + status + 8, 0);
        dma_write(DMA_OFFSET + status + 12, (STATUS_STAGE << 10) | IOC | 1);
        // Publish setup last after the rest of the TD has been initialized.
        dma_write_pair(DMA_OFFSET + setup, ((length as u64) << 48) | 0x0100_0680);
        dma_write(DMA_OFFSET + setup + 8, 8);
        fence(Ordering::Release);
        dma_write(
            DMA_OFFSET + setup + 12,
            (SETUP_STAGE << 10) | IDT | (3 << 16) | 1,
        );
        fence(Ordering::SeqCst);
        io.regs.write(self.doorbell + 4, EP0); // Slot 1, endpoint zero.

        let end = deadline()?;
        while libtoren::clock_get().map_err(|_| "clock")? < end {
            let Some(event) = rings.next_event(io, end)? else {
                break;
            };
            if event.kind != TRANSFER_EVENT {
                ports.advance(io.regs, event.port()?, true)?;
                continue;
            }
            if event.slot != 1
                || event.endpoint != EP0
                || event.code != SUCCESS
                || event.pointer != self.dma + status
            {
                report(format_args!(
                    "xhci-driver: EP0 transfer failed: slot={} endpoint={} code={} pointer={:#x}\n",
                    event.slot, event.endpoint, event.code, event.pointer
                ));
                return Err("EP0 transfer failed");
            }
            let mut descriptor = [0; DEVICE_DESCRIPTOR_SIZE];
            for (index, chunk) in descriptor[..length].chunks_mut(4).enumerate() {
                let word = dma_read(DMA_OFFSET + DATA + index as u64 * 4).to_le_bytes();
                chunk.copy_from_slice(&word[..chunk.len()]);
            }
            return Ok(descriptor);
        }
        Err("EP0 transfer timed out")
    }
}
