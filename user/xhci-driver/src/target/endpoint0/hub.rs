// SPDX-License-Identifier: MIT OR Apache-2.0
//! USB 2.0 hubs on the xHCI driver (USB 2.0 chapter 11, xHCI 4.5.2 and
//! 6.2.2): set a hub up, then read its ports when its status change
//! endpoint reports them and enumerate the devices behind it. The request
//! encodings, route strings and the port state machine are in `crate::hub`.

use super::{
    ActiveSlot, CONFIGURE_ENDPOINT, Configured, EVALUATE_CONTEXT, Endpoint0, INPUT, INTERRUPT_RING,
    MAX_SLOTS, OUTPUT, SET_CONFIGURATION, Slots,
};
use crate::descriptor::InterruptIn;
use crate::hub::{
    self, ADDRESS_ATTEMPTS, CHANGE_BITS, GET_HUB_DESCRIPTOR, Hub, HubPort, Location, MAX_DEPTH,
    MAX_HUB_PORTS, PORT_POWER, PORT_RESET, Step,
};
use crate::layout::Cursor;
use crate::target::{EventRegisters, Rings, RootPorts, dma_read, dma_write, report};

/// The hub fields xHCI keeps in the Slot Context arrived with 0.96 (Linux
/// xhci_update_hub_device); 0.95 sets only the Hub bit, by Evaluate Context.
const HUB_FIELDS_VERSION: u16 = 0x96;
/// Time for a device's slot to go before its port is reset (`start_over`).
const START_OVER_NS: u64 = 100_000_000;

impl Endpoint0 {
    /// The Slot Context's first three words for this device: route string,
    /// speed, `entries`, root port and TT (`crate::hub::Location`).
    pub(in crate::target) fn write_slot_context(
        &self,
        slot_context: u64,
        entries: u32,
        hub: Option<(u8, u8)>,
    ) {
        for (index, word) in self
            .location
            .slot_context(self.speed, entries, hub)
            .into_iter()
            .enumerate()
        {
            dma_write(slot_context + 4 * index as u64, word);
        }
    }

    /// Configure a hub: its status change endpoint, SET_CONFIGURATION, the
    /// hub descriptor, the xHC's hub fields, then power on its ports.
    /// `None`: a hub this driver does not drive (logged).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn configure_hub(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: &mut Cursor,
        major: u8,
        value: u8,
        endpoint: InterruptIn,
    ) -> Result<Option<Hub>, &'static str> {
        let place = self.location;
        if major == 3 {
            // The hub's USB 2.0 half shows up on the paired USB 2 root port
            // and works there; SuperSpeed hub ports need the USB 3 hub class.
            report(format_args!(
                "xhci-driver: {place} USB 3 hub skipped: SuperSpeed hub ports not supported yet (its USB 2 ports work)\n"
            ));
            return Ok(None);
        }
        if place.depth >= MAX_DEPTH {
            report(format_args!(
                "xhci-driver: {place} hub skipped: more than {MAX_DEPTH} hubs in a chain\n"
            ));
            return Ok(None);
        }
        let input = self.offset + INPUT;
        let slot_context = input + self.context_size;
        for offset in (input..input + 33 * self.context_size).step_by(4) {
            dma_write(offset, 0);
        }
        let dci = u32::from(endpoint.address & 15) * 2 + 1;
        let context = slot_context + u64::from(dci) * self.context_size;
        let ring = self.dma + INTERRUPT_RING;
        for (word, value) in crate::hid::context(endpoint.interval, endpoint.max_packet, ring)
            .into_iter()
            .enumerate()
        {
            dma_write(context + word as u64 * 4, value);
        }
        dma_write(input + 4, 1 | (1 << dci));
        self.write_slot_context(slot_context, dci, None);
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
        if dma_read(self.offset + OUTPUT + u64::from(dci) * self.context_size) & 7 != 1 {
            return Err("hub status endpoint not running");
        }

        // 7 bytes plus two bitmaps of up to 16 bits each.
        let mut bytes = [0; 11];
        let length = self
            .control(io, rings, ports, transfer, GET_HUB_DESCRIPTOR, &mut bytes)?
            .ok_or("hub descriptor request stalled")?;
        let descriptor = hub::hub_descriptor(&bytes[..length]).ok_or("invalid hub descriptor")?;
        if descriptor.ports == 0 {
            report(format_args!("xhci-driver: {place} hub has no ports\n"));
            return Ok(None);
        }
        if descriptor.ports > MAX_HUB_PORTS {
            report(format_args!(
                "xhci-driver: {place} hub has {} ports, driving the first {MAX_HUB_PORTS}\n",
                descriptor.ports
            ));
        }

        // Tell the xHC this is a hub, so it schedules split transactions
        // through its TT. Copy the live Slot Context and change only the
        // hub fields, as Linux xhci_update_hub_device.
        let output = self.offset + OUTPUT;
        for offset in (0..self.context_size).step_by(4) {
            dma_write(slot_context + offset, dma_read(output + offset));
        }
        dma_write(slot_context + 12, 0);
        let fields = self.location.slot_context(
            self.speed,
            0,
            Some((descriptor.ports, descriptor.think_time)),
        );
        let command = if self.hci_version >= HUB_FIELDS_VERSION {
            dma_write(slot_context, dma_read(slot_context) | fields[0]);
            dma_write(
                slot_context + 4,
                (dma_read(slot_context + 4) & 0x00ff_ffff) | fields[1],
            );
            dma_write(
                slot_context + 8,
                (dma_read(slot_context + 8) & !(3 << 16)) | (fields[2] & (3 << 16)),
            );
            CONFIGURE_ENDPOINT
        } else {
            dma_write(slot_context, dma_read(slot_context) | (1 << 26));
            EVALUATE_CONTEXT
        };
        dma_write(input, 0);
        dma_write(input + 4, 1);
        if rings.issue(
            io,
            ports,
            self.doorbell,
            self.dma + INPUT,
            (command << 10) | (self.slot << 24),
            None,
        )? != self.slot
        {
            return Err("hub context completion for wrong slot");
        }
        report(format_args!(
            "xhci-driver: {place} hub slot context {:08x} {:08x} {:08x} {:08x}\n",
            dma_read(output),
            dma_read(output + 4),
            dma_read(output + 8),
            dma_read(output + 12),
        ));

        // Hubs without power switching accept and ignore PORT_POWER.
        let driven = descriptor.ports.min(MAX_HUB_PORTS);
        for port in 1..=driven {
            self.control(
                io,
                rings,
                ports,
                transfer,
                hub::set_port_feature(PORT_POWER, port),
                &mut [],
            )?
            .ok_or("hub port power request stalled")?;
        }
        let now = libtoren::clock_get().map_err(|_| "clock")?;
        report(format_args!(
            "xhci-driver: {place} hub ports={} speed_id={} think_time={} status DCI={dci}\n",
            descriptor.ports, self.speed, descriptor.think_time
        ));
        Ok(Some(Hub::new(
            driven,
            now.saturating_add(descriptor.power_good_ns),
        )))
    }
}

impl ActiveSlot {
    fn hub_request(
        &mut self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        setup: u64,
        buffer: &mut [u8],
    ) -> Result<Option<usize>, &'static str> {
        self.endpoint
            .control(io, rings, ports, &mut self.transfer, setup, buffer)
    }

    /// GET_STATUS for `port`, then clear the change bits it reports.
    /// `None`: the hub stalled a request.
    fn read_port(
        &mut self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        port: u8,
    ) -> Result<Option<(u16, u16)>, &'static str> {
        let mut bytes = [0; 4];
        let Some(length) =
            self.hub_request(io, rings, ports, hub::port_status(port), &mut bytes)?
        else {
            return Ok(None);
        };
        if length != bytes.len() {
            return Err("short hub port status");
        }
        let status = u16::from_le_bytes([bytes[0], bytes[1]]);
        let change = u16::from_le_bytes([bytes[2], bytes[3]]) & CHANGE_BITS;
        for feature in hub::change_features(change) {
            let request = hub::clear_port_feature(feature, port);
            if self
                .hub_request(io, rings, ports, request, &mut [])?
                .is_none()
            {
                return Ok(None);
            }
        }
        Ok(Some((status, change)))
    }

    fn repairing(&self) -> bool {
        self.receivers
            .iter()
            .flatten()
            .any(|receiver| receiver.repair.is_some())
    }
}

/// Retire every device at `location` or below it.
pub(in crate::target) fn retire_below(slots: &mut Slots, location: Location) {
    for slot in slots.iter_mut().flatten() {
        if location.contains(slot.location()) && !slot.retiring() {
            slot.queue_retirement();
        }
    }
}

/// Resets the hub port that the device at `location` is on, a little later, so that its slot can go first. Then it comes
/// back like one that has just been plugged in. Nothing for a device without a hub.
pub(in crate::target) fn start_over(slots: &mut Slots, location: Location, now: u64) {
    let Some(above) = location.depth.checked_sub(1) else {
        return;
    };
    let port = (location.route >> (4 * u32::from(above))) as usize & 15;
    let hub = slots
        .iter_mut()
        .flatten()
        .filter(|slot| slot.location().depth == above && slot.location().contains(location))
        .find_map(ActiveSlot::hub_mut);
    if let Some(state) = hub.and_then(|hub| hub.states.get_mut(port.checked_sub(1)?))
        && matches!(state, HubPort::Present)
    {
        *state = HubPort::Debounce(now.saturating_add(START_OVER_NS));
    }
}

/// A hub that goes away takes the devices behind it along.
pub(in crate::target) fn retire_orphans(slots: &mut Slots) {
    for index in 0..MAX_SLOTS {
        if let Some(location) = slots[index]
            .as_ref()
            .filter(|slot| slot.is_hub() && slot.retiring())
            .map(ActiveSlot::location)
        {
            retire_below(slots, location);
        }
    }
}

/// Every hub has read its ports and finished its resets (boot scan).
pub(in crate::target) fn settled(slots: &Slots) -> bool {
    slots
        .iter()
        .flatten()
        .filter(|slot| !slot.retiring())
        .filter_map(ActiveSlot::hub)
        .all(Hub::settled)
}

/// Read the ports hubs reported or whose timers are due, and set up a
/// device whose port finished reset. Control transfers and commands run
/// synchronously on the shared rings, so only while no runtime command or
/// endpoint repair is outstanding, and at most one new device per call.
/// Lowers `wake` to the next hub timer. Returns a new device's slot index.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(in crate::target) fn service(
    io: &EventRegisters<'_>,
    rings: &mut Rings,
    ports: &mut RootPorts,
    slots: &mut Slots,
    template: &Endpoint0,
    slots_enabled: u32,
    now: u64,
    wake: &mut u64,
) -> Option<usize> {
    let busy = !rings.runtime_command_ready()
        || rings.abort_deadline.is_some()
        || slots.iter().flatten().any(ActiveSlot::repairing);
    // Only one device at address 0 at a time on this controller.
    let mut resetting = slots
        .iter()
        .flatten()
        .filter_map(ActiveSlot::hub)
        .any(Hub::any_in_reset);
    ports.turns.hub = resetting;
    resetting |= !ports.turns.is_free();
    for index in 0..MAX_SLOTS {
        let Some(slot) = slots[index].as_mut() else {
            continue;
        };
        let Some(mut state) = slot.hub().copied().filter(|_| !slot.retiring()) else {
            continue;
        };
        if busy {
            // The end of what the controller is busy with wakes the caller too, so there is no hurry for what is late already.
            if let Some(at) = state.next_deadline(now).filter(|&at| at > now) {
                *wake = (*wake).min(at);
            }
            continue;
        }
        let location = slot.location();
        let (hub_slot, hub_speed) = (slot.endpoint.slot as u8, slot.endpoint.speed);
        let mut detached = 0u16;
        let mut failed = None;
        let mut ready = None;
        for port in 1..=state.ports {
            if !state.due(port, now) {
                continue;
            }
            state.changed &= !(1 << port);
            let entry = usize::from(port) - 1;
            let step = match slot.read_port(io, rings, ports, port) {
                Ok(Some((status, change))) => {
                    state.states[entry].observe(status, change, now, !resetting)
                }
                Ok(None) => {
                    report(format_args!(
                        "xhci-driver: {location} hub port {port} request stalled\n"
                    ));
                    state.states[entry] = HubPort::Failed;
                    continue;
                }
                Err(error) => {
                    failed = Some(error);
                    break;
                }
            };
            match step {
                Step::Nothing => {}
                Step::Detach => {
                    if let Some(child) = location.child(hub_slot, hub_speed, port, 3) {
                        report(format_args!("xhci-driver: {child} device detached\n"));
                    }
                    detached |= 1 << port;
                }
                Step::Reset => {
                    resetting = true;
                    ports.turns.hub = true;
                    state.attempts[entry] = 0;
                    match slot.hub_request(
                        io,
                        rings,
                        ports,
                        hub::set_port_feature(PORT_RESET, port),
                        &mut [],
                    ) {
                        Ok(Some(_)) => {}
                        Ok(None) => state.states[entry] = HubPort::Failed,
                        Err(error) => {
                            failed = Some(error);
                            break;
                        }
                    }
                }
                Step::Fail => report(format_args!(
                    "xhci-driver: {location} hub port {port} reset failed\n"
                )),
                Step::Enumerate(speed) => {
                    ready = Some((port, speed));
                    break;
                }
            }
        }
        if let Some(hub) = slot.hub_mut() {
            *hub = state;
        }
        // After the reads: they start debounce and reset timers.
        if let Some(at) = state.next_deadline(now) {
            *wake = (*wake).min(at);
        }
        for port in 1..=MAX_HUB_PORTS {
            if detached & (1 << port) != 0
                && let Some(child) = location.child(hub_slot, hub_speed, port, 3)
            {
                retire_below(slots, child);
            }
        }
        if let Some(error) = failed {
            report(format_args!(
                "xhci-driver: {location} hub failed: {error}\n"
            ));
            retire_below(slots, location);
            continue;
        }
        if let Some((port, speed)) = ready {
            ports.turns.hub = true;
            *wake = now;
            return enumerate_child(
                io,
                rings,
                ports,
                slots,
                template,
                slots_enabled,
                index,
                port,
                speed,
            );
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn enumerate_child(
    io: &EventRegisters<'_>,
    rings: &mut Rings,
    ports: &mut RootPorts,
    slots: &mut Slots,
    template: &Endpoint0,
    slots_enabled: u32,
    hub_index: usize,
    port: u8,
    speed: u32,
) -> Option<usize> {
    let hub = slots[hub_index].as_ref()?;
    let entry = usize::from(port) - 1;
    let attempt = hub.hub()?.attempts[entry];
    let Some(location) =
        hub.location()
            .child(hub.endpoint.slot as u8, hub.endpoint.speed, port, speed)
    else {
        report(format_args!(
            "xhci-driver: {} hub port {port} skipped: too deep\n",
            hub.location()
        ));
        return None;
    };
    report(format_args!(
        "xhci-driver: {location} connected speed_id={speed} tt={}:{}\n",
        location.tt_slot, location.tt_port
    ));
    if slots.iter().flatten().count() >= slots_enabled as usize {
        report(format_args!(
            "xhci-driver: no available slot for {location}\n"
        ));
        return None;
    }
    match template.attempt(io, rings, ports, location, speed, u32::from(attempt), slots) {
        Ok(Configured::Active(index)) => Some(index),
        Ok(Configured::Skipped) => None,
        Ok(Configured::AddressFailed) => {
            // As on root ports: reset the port and address again, three times.
            clear_tt(io, rings, ports, slots, location);
            let hub = slots[hub_index].as_mut()?;
            // What the hub says about the port now (connected, enabled, speed).
            if let Ok(Some((status, change))) = hub.read_port(io, rings, ports, port) {
                report(format_args!(
                    "xhci-driver: {location} hub port status={status:#06x} change={change:#06x}\n"
                ));
            }
            let mut state = *hub.hub()?;
            state.attempts[entry] += 1;
            if state.attempts[entry] >= ADDRESS_ATTEMPTS {
                report(format_args!(
                    "xhci-driver: {location} skipped: addressing failed {ADDRESS_ATTEMPTS} times\n"
                ));
                state.states[entry] = HubPort::Failed;
            } else {
                report(format_args!(
                    "xhci-driver: {location} address attempt {}: resetting hub port\n",
                    state.attempts[entry] + 1
                ));
                let reset = hub.hub_request(
                    io,
                    rings,
                    ports,
                    hub::set_port_feature(PORT_RESET, port),
                    &mut [],
                );
                state.states[entry] = match (reset, libtoren::clock_get()) {
                    (Ok(Some(_)), Ok(now)) => HubPort::resetting(now),
                    _ => HubPort::Failed,
                };
            }
            *hub.hub_mut()? = state;
            None
        }
        Err(error) => {
            report(format_args!(
                "xhci-driver: {location} enumeration aborted: {error}\n"
            ));
            None
        }
    }
}

/// After a failed transfer to a full or low speed device behind a
/// Transaction Translator, clear both directions of its EP0 in the TT, as
/// Linux does (`usb_hub_clear_tt_buffer`): a TT that keeps the failed split
/// transaction can fail every later one. The device is still at address 0
/// when addressing fails at the descriptor read, which is where it fails.
fn clear_tt(
    io: &EventRegisters<'_>,
    rings: &mut Rings,
    ports: &mut RootPorts,
    slots: &mut Slots,
    location: Location,
) {
    if location.tt_slot == 0 {
        return;
    }
    let Some(tt_hub) = slots
        .iter_mut()
        .flatten()
        .find(|slot| slot.is_hub() && slot.endpoint.slot == u32::from(location.tt_slot))
    else {
        return;
    };
    for inbound in [true, false] {
        let request = hub::clear_tt_buffer(0, inbound);
        if !matches!(
            tt_hub.hub_request(io, rings, ports, request, &mut []),
            Ok(Some(_))
        ) {
            report(format_args!(
                "xhci-driver: {location} CLEAR_TT_BUFFER failed\n"
            ));
            return;
        }
    }
    report(format_args!("xhci-driver: {location} TT buffer cleared\n"));
}
