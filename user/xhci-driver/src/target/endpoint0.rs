// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{
    DCBAA, Event, EventRegisters, PAGE, Rings, RootPorts, SUCCESS, TRB_SIZE, deadline, dma_read,
    dma_write, dma_write_pair, report,
};
use crate::descriptor::{
    CONFIG_HEADER_SIZE, DEVICE_DESCRIPTOR_SIZE, MAX_CONFIG_SIZE, configuration,
    configuration_length, device_ids, ep0_max_packet, short_packet_length,
};
use crate::layout::{Cursor, TRANSFER_ENTRIES, TRANSFER_SLOTS};
use crate::ports::PortState;
use core::sync::atomic::{Ordering, fence};

pub(super) const DMA_OFFSET: u64 = 0x40_0000;
pub(super) const DMA_PAGES: u32 = 2;
const INPUT: u64 = 0;
const OUTPUT: u64 = PAGE;
const TRANSFER_RING: u64 = 2304;
const DATA: u64 = 2560;
const _: () =
    assert!(33 * 64 <= TRANSFER_RING && TRANSFER_RING + TRANSFER_ENTRIES * TRB_SIZE <= DATA);
const _: () = assert!(DATA + MAX_CONFIG_SIZE as u64 <= OUTPUT && 32 * 64 <= PAGE);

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
const SHORT_PACKET: u32 = 13;
const CHAIN: u32 = 1 << 4;
const DEVICE_DESCRIPTOR: u8 = 1;
const CONFIG_DESCRIPTOR: u8 = 2;
const EP0: u32 = 1;

pub(super) fn is_retiring_transfer(event: &Event, first: u64) -> bool {
    event.kind == TRANSFER_EVENT
        && event.slot == 1
        && event.endpoint == EP0
        && (first..first + TRANSFER_SLOTS * TRB_SIZE).contains(&event.pointer)
        && event.pointer.is_multiple_of(TRB_SIZE)
}

pub(super) struct Endpoint0 {
    pub dma: u64,
    pub doorbell: u64,
    pub context_size: u64,
    pub wrap_probe: bool,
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
        let mut transfer = Cursor::new();
        if self.wrap_probe {
            // Start a test TD two entries before the link. Seed skipped
            // entries with the old cycle so they are inactive after wrap.
            transfer.index = TRANSFER_SLOTS - 2;
            for index in 0..transfer.index {
                dma_write(DMA_OFFSET + TRANSFER_RING + index * TRB_SIZE + 12, 1);
            }
        }
        report(format_args!(
            "xhci-driver: EP0 initial dequeue index={}\n",
            transfer.index
        ));
        let dequeue = self.dma + TRANSFER_RING + transfer.index * TRB_SIZE;
        dma_write_pair(endpoint + 8, dequeue | 1);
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
            let mut prefix = [0; 8];
            if self.read_descriptor(
                io,
                rings,
                ports,
                &mut transfer,
                DEVICE_DESCRIPTOR,
                &mut prefix,
            )? != prefix.len()
            {
                return Err("short device descriptor header");
            }
            if self.wrap_probe {
                let link_control =
                    dma_read(DMA_OFFSET + TRANSFER_RING + TRANSFER_SLOTS * TRB_SIZE + 12);
                if !transfer.wrapped || link_control & CHAIN != 0 {
                    return Err("EP0 wrap probe did not cross an unchained Link TRB");
                }
                report(format_args!(
                    "xhci-driver: EP0 control transfer crossed unchained Link TRB\n"
                ));
            }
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
            // Request a larger buffer than the fixed-length descriptor.
            // The data TRB will report a short packet before status completes.
            let mut descriptor = [0; 64];
            let actual = self.read_descriptor(
                io,
                rings,
                ports,
                &mut transfer,
                DEVICE_DESCRIPTOR,
                &mut descriptor,
            )?;
            let descriptor: &[u8; DEVICE_DESCRIPTOR_SIZE] = descriptor[..actual]
                .try_into()
                .map_err(|_| "wrong device descriptor length")?;
            if descriptor[..8] != prefix {
                return Err("device descriptor changed between reads");
            }
            let (vid, pid) = device_ids(descriptor).ok_or("invalid device descriptor")?;
            report(format_args!(
                "xhci-driver: root port {port} device descriptor vid={vid:04x} pid={pid:04x}\n"
            ));
            let mut header = [0; CONFIG_HEADER_SIZE];
            if self.read_descriptor(
                io,
                rings,
                ports,
                &mut transfer,
                CONFIG_DESCRIPTOR,
                &mut header,
            )? != header.len()
            {
                return Err("short configuration descriptor header");
            }
            let total =
                configuration_length(&header).ok_or("invalid configuration wTotalLength")?;
            let mut configuration_bytes = [0; MAX_CONFIG_SIZE];
            let actual = self.read_descriptor(
                io,
                rings,
                ports,
                &mut transfer,
                CONFIG_DESCRIPTOR,
                &mut configuration_bytes[..total],
            )?;
            if actual != total || configuration_bytes[..CONFIG_HEADER_SIZE] != header {
                return Err("configuration descriptor length or header changed");
            }
            let config = configuration(
                &configuration_bytes[..actual], protocol.major, speed, |interface, alternate, declared, found| {
                    report(format_args!(
                        "xhci-driver: root port {port} interface {interface} alternate {alternate} endpoint count mismatch: declared={declared} found={found}\n",
                    ));
                },
            ).ok_or("malformed configuration descriptor")?;
            report(format_args!(
                "xhci-driver: root port {port} configuration value={} bytes={actual}\n",
                config.value,
            ));
            report(format_args!(
                "xhci-driver: root port {port} boot HID keyboards={} mice={}\n",
                config.keyboards, config.mice,
            ));
            for (kind, candidate) in [("keyboard", config.keyboard), ("mouse", config.mouse)] {
                if let Some(endpoint) = candidate {
                    report(format_args!(
                        "xhci-driver: root port {port} boot {kind} interface={} endpoint={:#04x} max_packet={} interval={}\n",
                        endpoint.interface,
                        endpoint.address,
                        endpoint.max_packet,
                        endpoint.interval,
                    ));
                }
            }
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

    /// Publish one control read TD. The Setup TRB's cycle is committed last,
    /// so the controller cannot fetch a partially written TD across the link.
    fn enqueue_read(&self, cursor: &mut Cursor, kind: u8, length: usize) -> (u64, u64) {
        let mut addresses = [0; 3];
        let mut setup_control = 0;
        let request = ((length as u64) << 48) | (u64::from(kind) << 24) | 0x0680;
        let stages = [
            (request, 8, (SETUP_STAGE << 10) | IDT | (3 << 16)),
            (
                self.dma + DATA,
                length as u32,
                (DATA_STAGE << 10) | IN | ISP,
            ),
            (0, 0, (STATUS_STAGE << 10) | IOC),
        ];
        for (index, (parameter, status, flags)) in stages.into_iter().enumerate() {
            let offset = TRANSFER_RING + cursor.index * TRB_SIZE;
            addresses[index] = offset;
            let control = flags | cursor.cycle;
            dma_write_pair(DMA_OFFSET + offset, parameter);
            dma_write(DMA_OFFSET + offset + 8, status);
            if index == 0 {
                setup_control = control;
            } else {
                dma_write(DMA_OFFSET + offset + 12, control);
            }

            if cursor.index + 1 == TRANSFER_SLOTS {
                let link = DMA_OFFSET + TRANSFER_RING + TRANSFER_SLOTS * TRB_SIZE;
                // A Link TRB inherits CH from the preceding stage, which
                // is unchained for each TRB of this control transfer.
                let chain = control & CHAIN;
                dma_write_pair(link, self.dma + TRANSFER_RING);
                dma_write(link + 8, 0);
                dma_write(
                    link + 12,
                    (super::LINK << 10) | super::TOGGLE_CYCLE | chain | cursor.cycle,
                );
            }
            cursor.advance(TRANSFER_SLOTS);
        }
        fence(Ordering::Release);
        dma_write(DMA_OFFSET + addresses[0] + 12, setup_control);
        fence(Ordering::SeqCst);
        (self.dma + addresses[1], self.dma + addresses[2])
    }

    fn read_descriptor(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        cursor: &mut Cursor,
        kind: u8,
        descriptor: &mut [u8],
    ) -> Result<usize, &'static str> {
        let length = descriptor.len();
        if length == 0 || length > MAX_CONFIG_SIZE {
            return Err("invalid EP0 request length");
        }
        let (data, status) = self.enqueue_read(cursor, kind, length);
        io.regs.write(self.doorbell + 4, EP0); // Slot 1, endpoint zero.

        let mut short = None;
        let end = deadline()?;
        while libtoren::clock_get().map_err(|_| "clock")? < end {
            let Some(event) = rings.next_event(io, end)? else {
                break;
            };
            if event.kind != TRANSFER_EVENT {
                ports.advance(io.regs, event.port()?, true)?;
                continue;
            }
            if event.slot == 1 && event.endpoint == EP0 {
                if event.pointer == data && event.code == SHORT_PACKET && short.is_none() {
                    short = Some(
                        short_packet_length(length, event.residual)
                            .ok_or("invalid EP0 residual length")?,
                    );
                    continue;
                }
                if event.pointer == status && event.code == SUCCESS && event.residual == 0 {
                    let actual = short.unwrap_or(length);
                    for (index, chunk) in descriptor[..actual].chunks_mut(4).enumerate() {
                        let word = dma_read(DMA_OFFSET + DATA + index as u64 * 4).to_le_bytes();
                        chunk.copy_from_slice(&word[..chunk.len()]);
                    }
                    return Ok(actual);
                }
            }
            report(format_args!(
                "xhci-driver: EP0 transfer failed: slot={} endpoint={} code={} residual={} pointer={:#x}\n",
                event.slot, event.endpoint, event.code, event.residual, event.pointer,
            ));
            return Err("EP0 transfer failed");
        }
        Err("EP0 transfer timed out")
    }
}
