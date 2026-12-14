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
const CONFIGURE_ENDPOINT: u32 = 12;
const INTERRUPT_RING: u64 = 3584;
const RING_BYTES: u64 = TRANSFER_ENTRIES * TRB_SIZE;
const _: () = assert!(
    DATA + MAX_CONFIG_SIZE as u64 <= INTERRUPT_RING && INTERRUPT_RING + 2 * RING_BYTES <= OUTPUT
);
const REPORT_BUFFERS: u64 = OUTPUT + 32 * 64;
const REPORT_BUFFER_BYTES: u64 = 1024;
const _: () = assert!(REPORT_BUFFERS + 2 * REPORT_BUFFER_BYTES <= 2 * PAGE);
const NORMAL: u32 = 1;
const IOC: u32 = 1 << 5;
const ISP: u32 = 1 << 2;
const SET_CONFIGURATION: u64 = 0x0900;
use crate::hid::{self, Mode};
const EVALUATE_CONTEXT: u32 = 13;
const STOP_ENDPOINT: u32 = 15;
const RESET_ENDPOINT: u32 = 14;
const SET_DEQUEUE: u32 = 16;
const STALL: u32 = 6;
const TRANSFER_EVENT: u32 = 32;
const SHORT_PACKET: u32 = 13;
const CHAIN: u32 = 1 << 4;
const DEVICE_DESCRIPTOR: u8 = 1;
const CONFIG_DESCRIPTOR: u8 = 2;
const EP0: u32 = 1;

#[derive(Clone, Copy)]
pub(super) struct RetiringTransfers {
    pub(super) ep0: u64,
    interrupt: [Option<u32>; 2],
}

pub(super) fn is_retiring_transfer(event: &Event, retiring: RetiringTransfers) -> bool {
    if event.kind != TRANSFER_EVENT || event.slot != 1 || !event.pointer.is_multiple_of(TRB_SIZE) {
        return false;
    }
    if event.endpoint == EP0 {
        return (retiring.ep0..retiring.ep0 + TRANSFER_SLOTS * TRB_SIZE).contains(&event.pointer);
    }
    retiring
        .interrupt
        .iter()
        .enumerate()
        .any(|(index, endpoint)| {
            let first = retiring.ep0 - TRANSFER_RING + INTERRUPT_RING + index as u64 * RING_BYTES;
            *endpoint == Some(event.endpoint)
                && (first..first + TRANSFER_SLOTS * TRB_SIZE).contains(&event.pointer)
        })
}

struct ReceiveEndpoint {
    dci: u32,
    packet: u16,
    cursor: Cursor,
    pending: u64,
    reports: u32,
    input_seen: bool,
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

        let mut retiring = RetiringTransfers {
            ep0: self.dma + TRANSFER_RING,
            interrupt: [None; 2],
        };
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
            if config.keyboard.is_none() && config.mouse.is_none() {
                return Ok(());
            }
            if let (Some(k), Some(m)) = (config.keyboard, config.mouse)
                && (k.address == m.address || k.interface == m.interface)
            {
                return Err("conflicting HID interfaces");
            }

            // Rebuild the input context without changing the live EP0 ring.
            for offset in (input..input + 33 * self.context_size).step_by(4) {
                dma_write(offset, 0);
            }
            let candidates = [("keyboard", config.keyboard), ("mouse", config.mouse)];
            let mut add = 1u32;
            let mut last = 1;
            for (index, (_, candidate)) in candidates.iter().enumerate() {
                let Some(ep) = candidate else { continue };
                let dci = u32::from(ep.address & 15) * 2 + 1;
                add |= 1 << dci;
                last = last.max(dci);
                let ctx = slot_context + u64::from(dci) * self.context_size;
                let ring = self.dma + INTERRUPT_RING + index as u64 * RING_BYTES;
                for (word, value) in hid::context(ep.interval, ep.max_packet, ring)
                    .into_iter()
                    .enumerate()
                {
                    dma_write(ctx + word as u64 * 4, value);
                }
            }
            dma_write(input + 4, add);
            dma_write(slot_context, (last << 27) | (speed << 20));
            dma_write(slot_context + 4, (port as u32) << 16);
            if rings.issue(
                io,
                ports,
                self.doorbell,
                self.dma + INPUT,
                (CONFIGURE_ENDPOINT << 10) | (slot << 24),
                None,
            )? != slot
            {
                return Err("configure completion for wrong slot");
            }
            self.control(
                io,
                rings,
                ports,
                &mut transfer,
                SET_CONFIGURATION | (u64::from(config.value) << 16),
                &mut [],
            )?
            .ok_or("SET_CONFIGURATION stalled")?;
            let mut receivers = [None, None];
            for (index, (kind, candidate)) in candidates.into_iter().enumerate() {
                let Some(ep) = candidate else { continue };
                let dci = u32::from(ep.address & 15) * 2 + 1;
                let state = dma_read(DMA_OFFSET + OUTPUT + u64::from(dci) * self.context_size) & 7;
                if state != 1 {
                    return Err("interrupt IN endpoint not running");
                }
                if self.wrap_probe {
                    // Reserved HID class request on the QEMU fixture. A subsequent
                    // SET_PROTOCOL must succeed on the same recovered EP0.
                    if self
                        .control(
                            io,
                            rings,
                            ports,
                            &mut transfer,
                            0xff21 | (u64::from(ep.interface) << 32),
                            &mut [],
                        )?
                        .is_some()
                    {
                        return Err("expected test STALL");
                    }
                    report(format_args!("xhci-driver: EP0 recovered from test STALL\n"));
                }
                let (mode, idle) =
                    hid::activate(kind == "keyboard", ep.interface, |request, buf| {
                        let request = if self.wrap_probe
                            && ((kind == "keyboard" && request & 0xffff == 0x0b21)
                                || (kind == "mouse" && !buf.is_empty()))
                        {
                            (request & !0xff00) | 0xff00
                        } else {
                            request
                        };
                        self.control(io, rings, ports, &mut transfer, request, buf)
                    })?;
                let status = match mode {
                    Mode::Skip => {
                        // Remove the rejected endpoint before any report ring
                        // can be armed. The Configure Endpoint drop flag
                        // disables the context without disturbing EP0.
                        // Confirm the endpoint is stopped while its output
                        // context is still within the slot's Context Entries.
                        let output = DMA_OFFSET + OUTPUT;
                        if rings.issue(
                            io,
                            ports,
                            self.doorbell,
                            0,
                            (STOP_ENDPOINT << 10) | (dci << 16) | (slot << 24),
                            None,
                        )? != slot
                            || dma_read(output + u64::from(dci) * self.context_size) & 7 != 3
                        {
                            return Err("skipped HID endpoint did not stop");
                        }
                        let mask = 1 << dci;
                        add &= !mask;
                        last = hid::context_entries(add);
                        // After shrinking the slot, only endpoint contexts
                        // within Context Entries are used for state readback.
                        dma_write(input, mask);
                        dma_write(input + 4, 1);
                        dma_write(slot_context, (last << 27) | (speed << 20));
                        if rings.issue(
                            io,
                            ports,
                            self.doorbell,
                            self.dma + INPUT,
                            (CONFIGURE_ENDPOINT << 10) | (slot << 24),
                            None,
                        )? != slot
                            || dma_read(output) >> 27 != last
                            || (dci <= last
                                && dma_read(output + u64::from(dci) * self.context_size) & 7 != 0)
                        {
                            return Err(
                                "skipped HID endpoint drop was not reflected in output context",
                            );
                        }
                        report(format_args!(
                            "xhci-driver: root port {port} {kind} endpoint disabled DCI={dci} context_entries={last}\n"
                        ));
                        report(format_args!(
                            "xhci-driver: root port {port} {kind} interface {} skipped after protocol failure\n",
                            ep.interface
                        ));
                        continue;
                    }
                    Mode::Unverified => "unverified (GET_PROTOCOL stalled)",
                    Mode::Verified => "verified",
                };
                report(format_args!(
                    "xhci-driver: root port {port} {kind} boot protocol {status} DCI={dci}\n"
                ));
                receivers[index] = Some(ReceiveEndpoint {
                    dci,
                    packet: ep.max_packet,
                    cursor: Cursor::new(),
                    pending: 0,
                    reports: 0,
                    input_seen: false,
                });
                if let Some(ok) = idle {
                    let result = if ok {
                        "accepted"
                    } else {
                        "stalled, continuing"
                    };
                    report(format_args!(
                        "xhci-driver: root port {port} keyboard SET_IDLE(0) {result}\n"
                    ));
                }
            }
            self.receive(io, rings, ports, port, &mut receivers, &mut retiring)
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
            Some(retiring),
        )? != slot
        {
            return Err("disable completion for wrong slot");
        }
        dma_write_pair(DCBAA + 8, 0);
        Ok(())
    }

    fn arm_report(&self, io: &EventRegisters<'_>, index: usize, receiver: &mut ReceiveEndpoint) {
        let ring = INTERRUPT_RING + index as u64 * RING_BYTES;
        let offset = ring + receiver.cursor.index * TRB_SIZE;
        let cycle = receiver.cursor.cycle;
        if receiver.cursor.index + 1 == TRANSFER_SLOTS {
            let link = DMA_OFFSET + ring + TRANSFER_SLOTS * TRB_SIZE;
            dma_write_pair(link, self.dma + ring);
            dma_write(link + 8, 0);
            dma_write(link + 12, (super::LINK << 10) | super::TOGGLE_CYCLE | cycle);
        }
        dma_write_pair(
            DMA_OFFSET + offset,
            self.dma + REPORT_BUFFERS + index as u64 * REPORT_BUFFER_BYTES,
        );
        dma_write(DMA_OFFSET + offset + 8, u32::from(receiver.packet));
        receiver.pending = self.dma + offset;
        receiver.cursor.advance(TRANSFER_SLOTS);
        fence(Ordering::Release);
        dma_write(DMA_OFFSET + offset + 12, (NORMAL << 10) | IOC | ISP | cycle);
        fence(Ordering::SeqCst);
        io.regs.write(self.doorbell + 4, receiver.dci);
    }

    fn receive(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        port: u64,
        receivers: &mut [Option<ReceiveEndpoint>; 2],
        retiring: &mut RetiringTransfers,
    ) -> Result<(), &'static str> {
        if receivers.iter().all(Option::is_none) {
            return Ok(());
        }
        let end = deadline()?;
        for (index, receiver) in receivers.iter_mut().enumerate() {
            if let Some(receiver) = receiver {
                retiring.interrupt[index] = Some(receiver.dci);
                self.arm_report(io, index, receiver);
                report(format_args!(
                    "xhci-driver: root port {port} report ring armed DCI={}\n",
                    receiver.dci
                ));
            }
        }
        // The enumeration probe owns one slot at a time. Bound the receive
        // window so other ports are still probed and the slot can be retired.
        while libtoren::clock_get().map_err(|_| "clock")? < end {
            let Some(event) = rings.next_event(io, end)? else {
                break;
            };
            if event.kind != TRANSFER_EVENT && event.kind != super::PORT_STATUS_CHANGE {
                report(format_args!(
                    "xhci-driver: ignoring event type {} during HID reception\n",
                    event.kind
                ));
                continue;
            }
            if event.kind != TRANSFER_EVENT {
                ports.advance(io.regs, event.port()?, true)?;
                if !matches!(ports.states[port as usize - 1], PortState::Ready) {
                    break;
                }
                continue;
            }
            let Some((index, receiver)) =
                receivers.iter_mut().enumerate().find_map(|(index, entry)| {
                    let receiver = entry.as_mut()?;
                    (event.slot == 1
                        && event.endpoint == receiver.dci
                        && event.pointer == receiver.pending)
                        .then_some((index, receiver))
                })
            else {
                return Err("unexpected HID transfer completion");
            };
            if !matches!(event.code, SUCCESS | SHORT_PACKET) {
                return Err("HID interrupt transfer failed");
            }
            let length = hid::interrupt_length(usize::from(receiver.packet), event.residual)
                .ok_or("invalid HID interrupt residual")?;
            if event.code == SUCCESS && event.residual != 0 {
                report(format_args!(
                    "xhci-driver: HID success with residual {} treated as short packet\n",
                    event.residual
                ));
            }
            let buffer = DMA_OFFSET + REPORT_BUFFERS + index as u64 * REPORT_BUFFER_BYTES;
            let input = match (index, length) {
                (0, 8) => {
                    let first = dma_read(buffer).to_le_bytes();
                    let second = dma_read(buffer + 4).to_le_bytes();
                    hid::keyboard_report([
                        first[0], first[1], first[2], first[3], second[0], second[1], second[2],
                        second[3],
                    ])
                    .map(|report| report.modifiers != 0 || report.keys != [0; 6])
                }
                (1, 3..) => {
                    let [buttons, x, y, _] = dma_read(buffer).to_le_bytes();
                    let report = hid::mouse_report([buttons, x, y]);
                    Some(report.buttons != 0 || report.x != 0 || report.y != 0)
                }
                _ => None,
            };
            if let Some(input) = input {
                receiver.input_seen |= input;
                receiver.reports = receiver.reports.saturating_add(1);
            }
            self.arm_report(io, index, receiver);
        }
        for receiver in receivers.iter().flatten() {
            report(format_args!(
                "xhci-driver: root port {port} DCI={} reports received={} input={}\n",
                receiver.dci, receiver.reports, receiver.input_seen
            ));
        }
        Ok(())
    }

    /// Publish a control read or a no-data request. The Setup TRB's cycle is committed last,
    /// so the controller cannot fetch a partially written TD across the link.
    fn enqueue_control(&self, cursor: &mut Cursor, setup: u64, length: usize) -> (u64, u64) {
        let mut addresses = [0; 3];
        let mut setup_control = 0;
        for (index, stage) in hid::stages(setup, length, self.dma + DATA)
            .into_iter()
            .enumerate()
        {
            let Some((parameter, status, flags)) = stage else {
                continue;
            };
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
        self.control(
            io,
            rings,
            ports,
            cursor,
            (u64::from(kind) << 24) | 0x0680,
            descriptor,
        )?
        .ok_or("descriptor request stalled")
    }

    fn control(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        cursor: &mut Cursor,
        setup: u64,
        descriptor: &mut [u8],
    ) -> Result<Option<usize>, &'static str> {
        let length = descriptor.len();
        if length > MAX_CONFIG_SIZE || (length != 0) != (setup & 0x80 != 0) {
            return Err("invalid EP0 request length");
        }
        let first = self.dma + TRANSFER_RING + cursor.index * TRB_SIZE;
        let (data, status) = self.enqueue_control(cursor, setup, length);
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
                if event.code == STALL
                    && hid::owns_control_trb(
                        event.pointer,
                        first,
                        (length != 0).then_some(data),
                        status,
                    )
                {
                    // Only one request is outstanding. Skip every remaining
                    // stage of the failed request, including across a link.
                    let next = (self.dma + TRANSFER_RING + cursor.index * TRB_SIZE)
                        | u64::from(cursor.cycle);
                    for (command, parameter) in [(RESET_ENDPOINT, 0), (SET_DEQUEUE, next)] {
                        if rings.issue(
                            io,
                            ports,
                            self.doorbell,
                            parameter,
                            (1 << 24) | (EP0 << 16) | (command << 10),
                            None,
                        )? != 1
                        {
                            return Err("wrong slot during EP0 recovery");
                        }
                    }
                    if self.wrap_probe && length != 0 {
                        report(format_args!(
                            "xhci-driver: EP0 recovered from IN request STALL at data={}\n",
                            event.pointer == data
                        ));
                    }
                    return Ok(None);
                }
                if length != 0
                    && event.pointer == data
                    && event.code == SHORT_PACKET
                    && short.is_none()
                {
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
                    return Ok(Some(actual));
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
