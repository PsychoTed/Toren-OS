// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{
    DCBAA, Event, EventRegisters, PAGE, Rings, RootPorts, SUCCESS, TRB_SIZE, deadline, dma_read,
    dma_write, dma_write_pair, report,
};
use crate::descriptor::{
    CONFIG_HEADER_SIZE, Configuration, DEVICE_DESCRIPTOR_SIZE, InterruptIn, MAX_CONFIG_SIZE,
    configuration, configuration_length, device_ids, ep0_max_packet, short_packet_length,
};
use crate::hub::{Hub, Location};
use crate::layout::{Cursor, TRANSFER_ENTRIES, TRANSFER_SLOTS};
use crate::ports::PortState;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use libtoren::dma::fence;

pub(super) mod disk;
pub(super) mod forward;
pub(super) mod hub;
pub(super) mod net;
pub(super) mod storage;

pub(super) const DMA_OFFSET: u64 = 0x40_0000;
pub(super) const DMA_PAGES: u32 = crate::layout::SLOT_DMA_PAGES;
/// Devices in use at the same time. A hub is one too.
pub(super) const MAX_SLOTS: usize = 16;

/// Every slot's state. It is too large for the 16 KiB stack.
pub(super) type Slots = [Option<ActiveSlot>; MAX_SLOTS];

struct SlotTable(UnsafeCell<Slots>);

// SAFETY: `slot_table` hands out the only reference, once.
unsafe impl Sync for SlotTable {}

/// The empty slot table. Call it once: a second call fails.
pub(super) fn slot_table() -> Result<&'static mut Slots, &'static str> {
    static TABLE: SlotTable = SlotTable(UnsafeCell::new([const { None }; MAX_SLOTS]));
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.swap(true, Ordering::Relaxed) {
        return Err("the slot table is in use");
    }
    // SAFETY: the flag lets one call through, so this is the only reference to the table.
    Ok(unsafe { &mut *TABLE.0.get() })
}
const INPUT: u64 = 0;
const OUTPUT: u64 = PAGE;
const TRANSFER_RING: u64 = 2304;
const DATA: u64 = 2560;
const _: () =
    assert!(33 * 64 <= TRANSFER_RING && TRANSFER_RING + TRANSFER_ENTRIES * TRB_SIZE <= DATA);
const _: () = assert!(DATA + MAX_CONFIG_SIZE as u64 <= OUTPUT && 32 * 64 <= PAGE);

const ENABLE_SLOT: u32 = 9;
pub(super) const DISABLE_SLOT: u32 = 10;
const ADDRESS_DEVICE: u32 = 11;
/// Linux waits 10 ms after SET_ADDRESS before the next request.
const SET_ADDRESS_SETTLE_NS: u64 = 10_000_000;

/// Let SET_ADDRESS settle before the next request, as Linux does
/// (hub_port_init: some devices need it).
fn settle_set_address() -> Result<(), &'static str> {
    let settle = libtoren::clock_get()
        .map_err(|_| "clock")?
        .saturating_add(SET_ADDRESS_SETTLE_NS);
    while libtoren::clock_get().map_err(|_| "clock")? < settle {
        libtoren::yield_now().map_err(|_| "settle yield")?;
    }
    Ok(())
}
const BLOCK_SET_ADDRESS: u32 = 1 << 9;
const ADDRESS_TIMEOUT_NS: u64 = 5_000_000_000;
const ADDRESS_ATTEMPTS: u32 = 3;

/// The outcome of one setup attempt. An active device is stored in its
/// entry of the slot table, not returned: moving an `ActiveSlot` (about
/// 1 KiB) through every caller's frame costs the 16 KiB user stack.
pub(super) enum Configured {
    /// In `slots[index]`.
    Active(usize),
    /// Disabled again: not a device this driver uses, or it failed later.
    Skipped,
    /// Disabled again after addressing failed: worth a port reset and retry.
    AddressFailed,
}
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
use crate::report;
const EVALUATE_CONTEXT: u32 = 13;
const STOP_ENDPOINT: u32 = 15;
const RESET_ENDPOINT: u32 = 14;
const SET_DEQUEUE: u32 = 16;
const STALL: u32 = 6;
const BABBLE: u32 = 3;
const TRANSACTION_ERROR: u32 = 4;
pub(super) const TRANSFER_EVENT: u32 = 32;
pub(super) const SHORT_PACKET: u32 = 13;
const CHAIN: u32 = 1 << 4;
const DEVICE_DESCRIPTOR: u8 = 1;
const CONFIG_DESCRIPTOR: u8 = 2;
const EP0: u32 = 1;
const EP0_TRANSACTION_ERROR: &str = "EP0 transaction error";
const DESCRIPTOR_ATTEMPTS: u32 = 3;
const UNMATCHED_REPORT_LOG: u8 = 6;
/// Hex dumps are diagnostics for unknown hardware: keep them to a screen.
const HEX_DUMP_LIMIT: usize = 256;

#[inline(never)]
/// Logs descriptor bytes 32 per line, so a photo of the screen is enough
/// to read a device's descriptors.
fn hex_dump(place: Location, label: &str, bytes: &[u8]) {
    let shown = &bytes[..bytes.len().min(HEX_DUMP_LIMIT)];
    for (line, chunk) in shown.chunks(32).enumerate() {
        let mut text = [0u8; 32 * 3];
        for (index, byte) in chunk.iter().enumerate() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            text[index * 3] = HEX[usize::from(byte >> 4)];
            text[index * 3 + 1] = HEX[usize::from(byte & 15)];
            text[index * 3 + 2] = b' ';
        }
        let text = core::str::from_utf8(&text[..chunk.len() * 3]).unwrap_or("");
        report(format_args!(
            "xhci-driver: {place} {label} +{:03x}: {text}\n",
            line * 32
        ));
    }
    if shown.len() < bytes.len() {
        report(format_args!(
            "xhci-driver: {place} {label}: {} more bytes not shown\n",
            bytes.len() - shown.len()
        ));
    }
}

#[derive(Default)]
struct ReportInputs {
    keyboard: Option<(InterruptIn, report::KeyboardLayout)>,
    mouse: Option<(InterruptIn, report::MouseLayout)>,
}

#[derive(Clone, Copy)]
pub(super) struct RetiringTransfers {
    pub(super) ep0: u64,
    slot: u32,
    interrupt: [Option<u32>; 2],
}

pub(super) fn is_retiring_transfer(event: &Event, retiring: RetiringTransfers) -> bool {
    if event.kind != TRANSFER_EVENT
        || event.slot != retiring.slot
        || !event.pointer.is_multiple_of(TRB_SIZE)
    {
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

use crate::layout::{CommandProgress, RecoveryStep, stopped_transfer};

#[derive(Clone, Copy)]
struct Recovery {
    end: Option<u64>,
    step: RecoveryStep,
}

struct ReceiveEndpoint {
    dci: u32,
    packet: u16,
    cursor: Cursor,
    pending: u64,
    stopped_pending: Option<u64>,
    reports: u32,
    input_seen: bool,
    repair: Option<Recovery>,
}

impl ReceiveEndpoint {
    fn new(endpoint: InterruptIn) -> Self {
        Self {
            dci: u32::from(endpoint.address & 15) * 2 + 1,
            packet: endpoint.max_packet,
            cursor: Cursor::new(),
            pending: 0,
            stopped_pending: None,
            reports: 0,
            input_seen: false,
            repair: None,
        }
    }
}

pub(super) struct ActiveSlot {
    endpoint: Endpoint0,
    port: u64,
    transfer: Cursor,
    recovery: crate::layout::RecoveryBudget,
    receivers: [Option<ReceiveEndpoint>; 2],
    retiring: RetiringTransfers,
    repair_index: Option<usize>,
    retiring_requested: bool,
    disable_timeouts: u8,
    /// The newest valid keyboard report, for the persistent driver.
    keyboard_report: Option<hid::KeyboardReport>,
    /// The newest mouse report and its wheel byte (0 without one).
    mouse_report: Option<(hid::MouseReport, i8)>,
    /// HID report layouts, or a hub's port state.
    function: Function,
    /// Undecoded report-protocol reports logged so far.
    unmatched_reports: u8,
    /// A storage device: its configured bulk endpoints.
    storage: Option<storage::Bulk>,
}

/// What a slot's interrupt endpoints carry. A device is a HID device, a
/// hub, a network adapter or the driver VM's, never two of them: sharing the space keeps `ActiveSlot`, of which
/// there are `MAX_SLOTS`, from growing.
#[allow(clippy::large_enum_variant)] // every slot has room for the largest anyway
enum Function {
    /// Report-protocol layouts per receiver (default = boot protocol).
    Hid([report::Layouts; 2]),
    /// A hub: its ports. Its status change endpoint is receiver 0.
    Hub(Hub),
    /// A network adapter. Its notification endpoint, if it has one, is receiver 0.
    Net(net::Adapter),
    /// The driver VM has it (`forward.rs`). From the device descriptor: the USB version, and the number of
    /// configurations.
    Guest { major: u8, configurations: u8 },
}

/// A bulk endpoint: its address in the descriptor, and the device address of its ring.
#[derive(Clone, Copy)]
struct BulkEndpoint {
    address: u8,
    packet: u16,
    ring: u64,
}

impl BulkEndpoint {
    /// The number the controller knows it by.
    fn dci(self) -> u32 {
        u32::from(self.address & 15) * 2 + u32::from(self.address >> 7)
    }
}

const BULK_OUT: u32 = 2;
const BULK_IN: u32 = 6;

impl ActiveSlot {
    pub(super) fn is_storage(&self) -> bool {
        self.storage.is_some()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Endpoint0 {
    pub slot: u32,
    pub offset: u64,
    pub dma: u64,
    pub doorbell: u64,
    pub context_size: u64,
    pub wrap_probe: bool,
    /// The device addresses of the storage devices' DMA pages and their data range (`storage.rs`);
    /// 0 without them.
    pub storage_dma: u64,
    pub storage_data: u64,
    /// `storage` mode: no other devices are used.
    pub storage_only: bool,
    /// The device address of the network adapter's DMA range (`net.rs`), 0 without one.
    pub net_dma: u64,
    /// The same for the driver VM's device (`forward.rs`).
    pub usb_dma: u64,
    /// HCIVERSION: hub fields go in by Configure Endpoint from 0.96 on.
    pub hci_version: u16,
    /// Where the device of `slot` sits, and its xHCI speed ID.
    pub location: Location,
    pub speed: u32,
}

impl Endpoint0 {
    pub(super) fn enumerate(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        port: u64,
        mut speed: u32,
        slots: &mut Slots,
    ) -> Result<Option<usize>, &'static str> {
        let location = Location::root(port as u8);
        // Like Linux hub_port_init: a device that fails addressing gets a
        // new slot after another port reset, a few times.
        for attempt in 0..ADDRESS_ATTEMPTS {
            if attempt > 0 {
                report(format_args!(
                    "xhci-driver: root port {port} address attempt {}: resetting port\n",
                    attempt + 1
                ));
                let Some(again) = ports.reset_port(io, rings, port as usize)? else {
                    report(format_args!(
                        "xhci-driver: root port {port} skipped: no device after port reset\n"
                    ));
                    return Ok(None);
                };
                speed = again;
            }
            match self.attempt(io, rings, ports, location, speed, attempt, slots)? {
                Configured::Active(index) => return Ok(Some(index)),
                Configured::Skipped => return Ok(None),
                Configured::AddressFailed => {}
            }
        }
        report(format_args!(
            "xhci-driver: root port {port} skipped: addressing failed {ADDRESS_ATTEMPTS} times\n"
        ));
        Ok(None)
    }

    /// Enable a slot for the device at `location` and set it up once.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn attempt(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        location: Location,
        speed: u32,
        attempt: u32,
        slots: &mut Slots,
    ) -> Result<Configured, &'static str> {
        let protocol = ports.protocols[usize::from(location.root_port) - 1];
        // Hubs here are USB 2.0 hubs (a USB 3 hub's SuperSpeed side is skipped).
        let major = if location.depth == 0 {
            protocol.major
        } else {
            2
        };
        let Some(initial) = ep0_max_packet(major, speed, None) else {
            report(format_args!(
                "xhci-driver: {location} skipped: unsupported EP0 speed\n"
            ));
            return Ok(Configured::Skipped);
        };
        let slot = rings.issue(
            io,
            ports,
            self.doorbell,
            0,
            (ENABLE_SLOT << 10) | (u32::from(protocol.slot_type) << 16),
            None,
        )?;
        if slot == 0 || slot as usize > MAX_SLOTS {
            return Err("invalid enabled slot");
        }
        let destination = &mut slots[slot as usize - 1];
        if destination.is_some() {
            return Err("enabled slot is still in use");
        }
        let offset = u64::from(slot - 1) * u64::from(DMA_PAGES) * PAGE;
        let endpoint = Self {
            slot,
            offset: self.offset + offset,
            dma: self.dma + offset,
            location,
            speed,
            ..*self
        };
        endpoint.configure(io, rings, ports, major, initial, attempt, destination)
    }

    /// Address Device, with BSR (no SET_ADDRESS, slot to Default) or
    /// without. SET_ADDRESS to a silent device can hold the command for
    /// seconds, so the deadline is Linux's 5 s command timeout.
    #[allow(clippy::too_many_arguments)]
    fn address(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        block_set_address: bool,
        force_timeout: bool,
    ) -> Result<(), &'static str> {
        let port = self.location.root_port;
        let control = (ADDRESS_DEVICE << 10)
            | (self.slot << 24)
            | if block_set_address {
                BLOCK_SET_ADDRESS
            } else {
                0
            };
        let now = libtoren::clock_get().map_err(|_| "clock")?;
        let completed = if force_timeout {
            // Test fixture: treat the real command as timed out at once.
            rings
                .await_abort(io, ports, now.saturating_add(ADDRESS_TIMEOUT_NS))
                .and_then(|()| rings.publish_command(io, self.doorbell, self.dma + INPUT, control))
                .and_then(|command| rings.complete(io, ports, command, None, now))
        } else {
            rings.issue_until(
                io,
                ports,
                self.doorbell,
                self.dma + INPUT,
                control,
                None,
                now.saturating_add(ADDRESS_TIMEOUT_NS),
            )
        };
        match completed {
            Ok(slot) if slot == self.slot => Ok(()),
            Ok(_) => Err("address completion for wrong slot"),
            Err(error) => {
                report(format_args!(
                    "xhci-driver: {} Address Device BSR={} failed: {error}; PORTSC={:#010x}\n",
                    self.location,
                    u32::from(block_set_address),
                    ports.status(io.regs, usize::from(port)),
                ));
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn configure(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        major: u8,
        initial: u32,
        attempt: u32,
        destination: &mut Option<ActiveSlot>,
    ) -> Result<Configured, &'static str> {
        let slot = self.slot;
        let place = self.location;
        let port = u64::from(place.root_port);
        let speed = self.speed;
        for offset in (self.offset..self.offset + u64::from(DMA_PAGES) * PAGE).step_by(4) {
            dma_write(offset, 0);
        }
        dma_write_pair(DCBAA + 8 * u64::from(slot), self.dma + OUTPUT);
        let input = self.offset + INPUT;
        let slot_context = input + self.context_size;
        let endpoint = slot_context + self.context_size;
        dma_write(input + 4, 0b11); // Add slot and EP0.
        // One context entry after the slot; route string and TT for hubs.
        self.write_slot_context(slot_context, 1, None);
        dma_write(endpoint + 4, (initial << 16) | (4 << 3) | (3 << 1)); // Control, CErr=3.
        let mut transfer = Cursor::new();
        if self.wrap_probe {
            // Start a test TD two entries before the link. Seed skipped
            // entries with the old cycle so they are inactive after wrap.
            transfer.index = TRANSFER_SLOTS - 2;
            for index in 0..transfer.index {
                dma_write(self.offset + TRANSFER_RING + index * TRB_SIZE + 12, 1);
            }
        }
        report(format_args!(
            "xhci-driver: EP0 initial dequeue index={}\n",
            transfer.index
        ));
        let dequeue = self.dma + TRANSFER_RING + transfer.index * TRB_SIZE;
        dma_write_pair(endpoint + 8, dequeue | 1);
        dma_write(endpoint + 16, 8); // Average TRB length.

        let retiring = RetiringTransfers {
            slot,
            ep0: self.dma + TRANSFER_RING,
            interrupt: [None; 2],
        };
        let mut receivers = [None, None];
        // Report-protocol layouts per receiver (default = boot protocol).
        let mut layouts = [report::Layouts::default(); 2];
        let mut bulk = None;
        let mut hub_ports = None;
        let mut network = None;
        let mut guest = None;
        let mut address_failed = false;
        let result = (|| {
            let status = ports.advance(io.regs, port as usize, false)?;
            // Behind a hub the root port carries the hub's speed.
            if !matches!(ports.states[port as usize - 1], PortState::Ready)
                || (place.depth == 0 && (status >> 10) & 0x0f != speed)
            {
                return Err("device changed before addressing");
            }
            // Linux and Windows order: enable EP0 without SET_ADDRESS, read
            // the descriptor header at address 0, then SET_ADDRESS. Some
            // devices do not answer a SET_ADDRESS that comes first (DOS-164).
            // Behind a hub the last attempt uses the old order instead
            // (SET_ADDRESS first, then the header), as Linux alternates the
            // two schemes on retries (`use_new_scheme`, DOS-213).
            let old_scheme =
                place.depth > 0 && attempt + 1 >= u32::from(crate::hub::ADDRESS_ATTEMPTS);
            self.address(io, rings, ports, !old_scheme, false)
                .inspect_err(|_| address_failed = true)?;
            if old_scheme {
                report(format_args!(
                    "xhci-driver: {place} addressing with SET_ADDRESS first\n"
                ));
                settle_set_address()?;
            }
            let mut prefix = [0; 8];
            if self
                .read_descriptor(
                    io,
                    rings,
                    ports,
                    &mut transfer,
                    DEVICE_DESCRIPTOR,
                    &mut prefix,
                )
                .inspect_err(|_| address_failed = true)?
                != prefix.len()
            {
                return Err("short device descriptor header");
            }
            if self.wrap_probe {
                let link_control =
                    dma_read(self.offset + TRANSFER_RING + TRANSFER_SLOTS * TRB_SIZE + 12);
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
            let packet =
                ep0_max_packet(major, speed, Some(prefix[7])).ok_or("invalid EP0 packet size")?;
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
            if !old_scheme {
                // SET_ADDRESS. Address Device reloads EP0 from the input
                // context: point it at the ring's current enqueue position.
                dma_write(input + 4, 0b11);
                dma_write_pair(
                    endpoint + 8,
                    (self.dma + TRANSFER_RING + transfer.index * TRB_SIZE)
                        | u64::from(transfer.cycle),
                );
                // CI fixture only (`ep0-wrap-probe` argument, QEMU port 2 holds a
                // USB stick): one forced SET_ADDRESS timeout exercises the retry.
                let force_timeout = self.wrap_probe && place == Location::root(2) && attempt == 0;
                self.address(io, rings, ports, false, force_timeout)
                    .inspect_err(|_| address_failed = true)?;
                if force_timeout {
                    return Err("forced Address Device timeout did not fail");
                }
                settle_set_address()?;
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
                "xhci-driver: {place} device descriptor vid={vid:04x} pid={pid:04x}\n"
            ));
            if self.usb_dma != 0 && crate::forward::wanted(vid, pid) {
                guest = self.for_guest(rings, major, descriptor[17]);
                if guest.is_some() {
                    return Ok(());
                }
            }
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
            let Some(total) = configuration_length(&header) else {
                let declared = u16::from_le_bytes([header[2], header[3]]);
                if header[..2] == [CONFIG_HEADER_SIZE as u8, CONFIG_DESCRIPTOR]
                    && header[5] != 0
                    && usize::from(declared) > MAX_CONFIG_SIZE
                {
                    // Cameras and audio devices (UVC/UAC) often have several KiB.
                    report(format_args!(
                        "xhci-driver: {place} configuration is {declared} bytes, over the {MAX_CONFIG_SIZE}-byte limit: device skipped\n"
                    ));
                    return Ok(());
                }
                hex_dump(place, "configuration header", &header);
                return Err("invalid configuration descriptor header");
            };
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
            if let Some(endpoint) =
                crate::descriptor::hub_endpoint(&configuration_bytes[..actual], major, speed)
            {
                let Some(found) = self.configure_hub(
                    io,
                    rings,
                    ports,
                    &mut transfer,
                    major,
                    configuration_bytes[5],
                    endpoint,
                )?
                else {
                    return Ok(());
                };
                hub_ports = Some(found);
                receivers[0] = Some(ReceiveEndpoint::new(endpoint));
                return Ok(());
            }
            if self.storage_only {
                // Only a Bulk-Only mass-storage device is used.
                let Some(info) = crate::descriptor::mass_storage(&configuration_bytes[..actual])
                else {
                    report(format_args!(
                        "xhci-driver: {place} not a USB mass-storage device: skipped\n"
                    ));
                    return Ok(());
                };
                let value = configuration_bytes[5];
                bulk = self.configure_bulk(io, rings, ports, &mut transfer, value, info)?;
                return Ok(());
            }
            let config = configuration(
                &configuration_bytes[..actual], major, speed, |interface, alternate, declared, found| {
                    report(format_args!(
                        "xhci-driver: {place} interface {interface} alternate {alternate} endpoint count mismatch: declared={declared} found={found}\n",
                    ));
                },
            ).ok_or("malformed configuration descriptor")?;
            report(format_args!(
                "xhci-driver: {place} configuration value={} bytes={actual}\n",
                config.value,
            ));
            report(format_args!(
                "xhci-driver: {place} boot HID keyboards={} mice={}\n",
                config.keyboards, config.mice,
            ));
            if self.storage_dma != 0
                && config.keyboards == 0
                && config.mice == 0
                && let Some(info) = crate::descriptor::mass_storage(&configuration_bytes[..actual])
            {
                if disk::is_wanted() {
                    let value = configuration_bytes[5];
                    bulk = self.configure_bulk(io, rings, ports, &mut transfer, value, info)?;
                } else {
                    report(format_args!(
                        "xhci-driver: {place} USB mass storage came after the disk was chosen: not used\n"
                    ));
                }
                return Ok(());
            }
            if config.reports_skipped > 0 {
                report(format_args!(
                    "xhci-driver: {place} {} HID interfaces skipped: limit {}\n",
                    config.reports_skipped,
                    crate::descriptor::MAX_REPORT_INTERFACES,
                ));
            }
            for (kind, candidate) in [("keyboard", config.keyboard), ("mouse", config.mouse)] {
                if let Some(endpoint) = candidate {
                    report(format_args!(
                        "xhci-driver: {place} boot {kind} interface={} endpoint={:#04x} max_packet={} interval={}\n",
                        endpoint.interface,
                        endpoint.address,
                        endpoint.max_packet,
                        endpoint.interval,
                    ));
                }
            }
            if config.keyboard.is_none()
                && config.mouse.is_none()
                && config.reports.iter().all(Option::is_none)
            {
                // Toren's own driver first: it is faster than the way through Linux.
                if self.net_dma != 0
                    && let Some((adapter, notify)) = self.configure_network(
                        io,
                        rings,
                        ports,
                        &mut transfer,
                        major,
                        descriptor[17],
                        &mut configuration_bytes,
                        actual,
                    )?
                {
                    network = Some(adapter);
                    receivers[0] = notify.map(ReceiveEndpoint::new);
                    return Ok(());
                }
                if self.usb_dma != 0 && crate::adapters::known(vid, pid) {
                    guest = self.for_guest(rings, major, descriptor[17]);
                    return Ok(());
                }
                if self.net_dma != 0 {
                    return Ok(());
                }
            }
            let mut keyboard = config.keyboard;
            let mut mouse = config.mouse;
            let mut configured = false;
            if keyboard.is_none()
                && config
                    .reports
                    .iter()
                    .flatten()
                    .any(|r| mouse.is_none_or(|m| m.interface != r.endpoint.interface))
            {
                configured = true;
                let found = self.report_inputs(
                    io,
                    rings,
                    ports,
                    &mut transfer,
                    &config,
                    &mut configuration_bytes,
                    actual,
                )?;
                if let Some((ep, layout)) = found.keyboard {
                    keyboard = Some(ep);
                    layouts[0].keyboard = Some(layout);
                }
                if let Some((ep, layout)) = found.mouse
                    && mouse.is_none()
                {
                    if keyboard.is_some_and(|k| k.address == ep.address) {
                        // Same endpoint: the mouse reports arrive on the
                        // keyboard's ring, told apart by report ID.
                        layouts[0].mouse = Some(layout);
                    } else if keyboard.is_none_or(|k| k.interface != ep.interface) {
                        mouse = Some(ep);
                        layouts[1].mouse = Some(layout);
                    }
                }
            }
            if keyboard.is_none() && mouse.is_none() {
                return Ok(());
            }
            if let (Some(k), Some(m)) = (keyboard, mouse)
                && (k.address == m.address || k.interface == m.interface)
            {
                return Err("conflicting HID interfaces");
            }

            // Rebuild the input context without changing the live EP0 ring.
            for offset in (input..input + 33 * self.context_size).step_by(4) {
                dma_write(offset, 0);
            }
            let candidates = [("keyboard", keyboard), ("mouse", mouse)];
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
            self.write_slot_context(slot_context, last, None);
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
            if !configured {
                self.control(
                    io,
                    rings,
                    ports,
                    &mut transfer,
                    SET_CONFIGURATION | (u64::from(config.value) << 16),
                    &mut [],
                )?
                .ok_or("SET_CONFIGURATION stalled")?;
            }
            for (index, (kind, candidate)) in candidates.into_iter().enumerate() {
                let Some(ep) = candidate else { continue };
                let dci = u32::from(ep.address & 15) * 2 + 1;
                let state = dma_read(self.offset + OUTPUT + u64::from(dci) * self.context_size) & 7;
                if state != 1 {
                    return Err("interrupt IN endpoint not running");
                }
                if layouts[index].active() {
                    // Report protocol: no SET_PROTOCOL, only SET_IDLE(0).
                    let idle = self
                        .control(
                            io,
                            rings,
                            ports,
                            &mut transfer,
                            hid::SET_IDLE_ZERO | (u64::from(ep.interface) << 32),
                            &mut [],
                        )?
                        .is_some();
                    report(format_args!(
                        "xhci-driver: {place} {kind} report protocol DCI={dci} mouse_reports={} SET_IDLE(0) {}\n",
                        layouts[index].mouse.is_some(),
                        if idle {
                            "accepted"
                        } else {
                            "stalled, continuing"
                        }
                    ));
                    receivers[index] = Some(ReceiveEndpoint::new(ep));
                    continue;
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
                        // Stop while the output endpoint context is still visible.
                        let output = self.offset + OUTPUT;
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
                        add &= !(1 << dci);
                        last = self.drop_interrupt(io, rings, ports, dci, add, deadline()?)?;
                        report(format_args!(
                            "xhci-driver: {place} {kind} endpoint disabled DCI={dci} context_entries={last}\n"
                        ));
                        report(format_args!(
                            "xhci-driver: {place} {kind} interface {} skipped after protocol failure\n",
                            ep.interface
                        ));
                        continue;
                    }
                    Mode::Unverified => "unverified (GET_PROTOCOL stalled)",
                    Mode::Verified => "verified",
                };
                report(format_args!(
                    "xhci-driver: {place} {kind} boot protocol {status} DCI={dci}\n"
                ));
                receivers[index] = Some(ReceiveEndpoint::new(ep));
                if let Some(ok) = idle {
                    let result = if ok {
                        "accepted"
                    } else {
                        "stalled, continuing"
                    };
                    report(format_args!(
                        "xhci-driver: {place} keyboard SET_IDLE(0) {result}\n"
                    ));
                }
            }
            Ok(())
        })();

        if let Err(error) = result {
            report(format_args!(
                "xhci-driver: {place} enumeration failed: {error}\n"
            ));
        }

        let active = ActiveSlot {
            endpoint: *self,
            port,
            transfer,
            recovery: Default::default(),
            receivers,
            retiring,
            repair_index: None,
            retiring_requested: false,
            disable_timeouts: 0,
            keyboard_report: None,
            mouse_report: None,
            function: match (hub_ports, network, guest) {
                (Some(hub), ..) => Function::Hub(hub),
                (None, Some(adapter), _) => Function::Net(adapter),
                (None, None, Some(guest)) => guest,
                (None, None, None) => Function::Hid(layouts),
            },
            unmatched_reports: 0,
            storage: bulk,
        };
        if result.is_ok()
            && (active.receivers.iter().any(Option::is_some)
                || active.storage.is_some()
                || matches!(active.function, Function::Net(_) | Function::Guest { .. }))
        {
            *destination = Some(active);
            return Ok(Configured::Active(slot as usize - 1));
        }
        // A timed-out command leaves an abort pending: give it its own
        // deadline before Disable Slot, so one silent device does not stop
        // enumeration of the other ports.
        if address_failed && place.depth > 0 {
            // What the xHC made of the contexts (DOS-213): slot dwords 0-3
            // (route, speed, root port, TT, address and slot state) and EP0
            // dwords 0-1 (state, packet size).
            let output = self.offset + OUTPUT;
            let endpoint = output + self.context_size;
            report(format_args!(
                "xhci-driver: {place} slot context {:08x} {:08x} {:08x} {:08x} EP0 {:08x} {:08x}\n",
                dma_read(output),
                dma_read(output + 4),
                dma_read(output + 8),
                dma_read(output + 12),
                dma_read(endpoint),
                dma_read(endpoint + 4),
            ));
        }
        let end = rings
            .abort_deadline
            .map_or(deadline()?, |abort| abort.max(deadline().unwrap_or(abort)));
        active.disable(io, rings, ports, end)?;
        Ok(if address_failed {
            Configured::AddressFailed
        } else {
            Configured::Skipped
        })
    }

    /// Add a device's bulk endpoints and, on the slot's first interrupt ring, `interrupt` to
    /// the slot, then SET_CONFIGURATION (`value`). The rings are zeroed.
    #[allow(clippy::too_many_arguments)]
    fn configure_bulk_pair(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: &mut Cursor,
        value: u8,
        bulk: [BulkEndpoint; 2],
        interrupt: Option<InterruptIn>,
    ) -> Result<(), &'static str> {
        let input = self.offset + INPUT;
        let slot_context = input + self.context_size;
        for offset in (input..input + 33 * self.context_size).step_by(4) {
            dma_write(offset, 0);
        }
        let mut add = 1;
        for endpoint in bulk {
            let dci = endpoint.dci();
            let kind = if dci & 1 != 0 { BULK_IN } else { BULK_OUT };
            let ctx = slot_context + u64::from(dci) * self.context_size;
            dma_write(
                ctx + 4,
                (u32::from(endpoint.packet) << 16) | (kind << 3) | (3 << 1),
            );
            dma_write_pair(ctx + 8, endpoint.ring | 1);
            dma_write(ctx + 16, 3072); // Average TRB length (xHCI 4.14.1.1: 3 KiB for bulk).
            add |= 1 << dci;
        }
        if let Some(ep) = interrupt {
            let dci = u32::from(ep.address & 15) * 2 + 1;
            let ctx = slot_context + u64::from(dci) * self.context_size;
            let words = hid::context(ep.interval, ep.max_packet, self.dma + INTERRUPT_RING);
            for (index, word) in words.into_iter().enumerate() {
                dma_write(ctx + index as u64 * 4, word);
            }
            add |= 1 << dci;
        }
        dma_write(input + 4, add);
        self.write_slot_context(slot_context, add.ilog2(), None);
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
        if (1..32).any(|dci| add & (1 << dci) != 0 && self.endpoint_state(dci) != 1) {
            return Err("bulk or notification endpoint not running");
        }
        Ok(())
    }

    fn endpoint_state(&self, dci: u32) -> u32 {
        dma_read(self.offset + OUTPUT + u64::from(dci) * self.context_size) & 7
    }

    /// No boot keyboard: look for keyboard and relative-mouse input
    /// reports in the HID report descriptors (report protocol, the default
    /// after SET_CONFIGURATION). Interface requests need the Configured
    /// state (USB 2.0, 9.4), so this configures the device first; the xHC
    /// learns the interrupt endpoints afterwards, as for SET_INTERFACE. Out
    /// of line so the boot-protocol path keeps its stack depth.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn report_inputs(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: &mut Cursor,
        config: &Configuration,
        buffer: &mut [u8; MAX_CONFIG_SIZE],
        config_length: usize,
    ) -> Result<ReportInputs, &'static str> {
        self.control(
            io,
            rings,
            ports,
            transfer,
            SET_CONFIGURATION | (u64::from(config.value) << 16),
            &mut [],
        )?
        .ok_or("SET_CONFIGURATION stalled")?;
        // Diagnostics for the next unknown device; the buffer is then
        // reused for the report descriptors.
        let place = self.location;
        hex_dump(place, "configuration", &buffer[..config_length]);
        let mut found = ReportInputs::default();
        for candidate in config.reports.iter().flatten() {
            if let (Some((k, _)), Some((m, _))) = (found.keyboard, found.mouse)
                && k.interface == m.interface
            {
                break;
            }
            let ep = candidate.endpoint;
            if config.mouse.is_some_and(|m| m.interface == ep.interface) {
                continue;
            }
            let wanted = usize::from(candidate.report_length).min(MAX_CONFIG_SIZE);
            let Some(actual) = self.control(
                io,
                rings,
                ports,
                transfer,
                hid::GET_REPORT_DESCRIPTOR | (u64::from(ep.interface) << 32),
                &mut buffer[..wanted],
            )?
            else {
                report(format_args!(
                    "xhci-driver: {place} interface {} report descriptor request stalled\n",
                    ep.interface
                ));
                continue;
            };
            let bytes = &buffer[..actual];
            if actual < usize::from(candidate.report_length) {
                report(format_args!(
                    "xhci-driver: {place} interface {} report descriptor incomplete: read {actual} of {} bytes (limit {MAX_CONFIG_SIZE})\n",
                    ep.interface, candidate.report_length,
                ));
            }
            let parsed = report::layouts(bytes);
            if parsed.is_none() {
                report(format_args!(
                    "xhci-driver: {place} interface {} skipped: report descriptor malformed or over a parser limit\n",
                    ep.interface,
                ));
            }
            let layouts = parsed.unwrap_or_default();
            // One line per interface: which top-level collections (usage
            // page:usage) and report IDs it has, e.g. 000d:0005 = touch pad.
            let mut summary = [0u8; report::MAX_APPLICATIONS * 18];
            let mut used = 0;
            for (usage, id) in layouts.applications.iter().flatten() {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let mut entry = [b' '; 18];
                for (index, shift) in [28, 24, 20, 16].into_iter().enumerate() {
                    entry[1 + index] = HEX[((usage >> shift) & 15) as usize];
                }
                entry[5] = b':';
                for (index, shift) in [12, 8, 4, 0].into_iter().enumerate() {
                    entry[6 + index] = HEX[((usage >> shift) & 15) as usize];
                }
                entry[10..14].copy_from_slice(b" id=");
                entry[14] = HEX[usize::from(id >> 4)];
                entry[15] = HEX[usize::from(id & 15)];
                summary[used..used + 16].copy_from_slice(&entry[..16]);
                used += 16;
            }
            report(format_args!(
                "xhci-driver: {place} interface {} report collections:{}\n",
                ep.interface,
                core::str::from_utf8(&summary[..used]).unwrap_or(""),
            ));
            // A collection that is there but cannot be used must not look like one that is
            // missing: the reader of the log would search in the wrong place.
            for (kind, usage, bytes) in [
                (
                    "keyboard",
                    report::KEYBOARD,
                    layouts.keyboard.map(|k| k.bytes),
                ),
                ("mouse", report::MOUSE, layouts.mouse.map(|m| m.bytes)),
            ] {
                let declared = layouts
                    .applications
                    .iter()
                    .flatten()
                    .any(|(u, _)| *u == usage);
                match bytes {
                    None if declared => report(format_args!(
                        "xhci-driver: {place} interface {} {kind} skipped: no report layout this driver supports\n",
                        ep.interface,
                    )),
                    Some(bytes) if bytes > ep.max_packet => report(format_args!(
                        "xhci-driver: {place} interface {} {kind} skipped: {bytes}-byte report over the endpoint's {}-byte packet\n",
                        ep.interface, ep.max_packet,
                    )),
                    _ => {}
                }
            }
            let keyboard = layouts
                .keyboard
                .filter(|k| k.bytes <= ep.max_packet && found.keyboard.is_none());
            let keyboard_here = keyboard.is_some()
                || found
                    .keyboard
                    .is_some_and(|(k, _)| k.interface == ep.interface);
            // A mouse beside the keyboard wins over one found earlier on
            // another interface: the Touch Cover 2 declares an unused mouse
            // (ID 12) on interface 1 and reports its touchpad as ID 2 next
            // to the keyboard on interface 2.
            let mouse = layouts.mouse.filter(|m| {
                m.bytes <= ep.max_packet
                    && match found.mouse {
                        None => true,
                        Some((earlier, _)) => keyboard_here && earlier.interface != ep.interface,
                    }
            });
            if let Some(found_keyboard) = keyboard {
                report(format_args!(
                    "xhci-driver: {place} report keyboard interface={} endpoint={:#04x} max_packet={} report_id={:?} modifiers_bit={:?} keys_bit={} keys={} bytes={} descriptor={}/{}\n",
                    ep.interface,
                    ep.address,
                    ep.max_packet,
                    found_keyboard.id,
                    found_keyboard.modifiers,
                    found_keyboard.keys,
                    found_keyboard.key_count,
                    found_keyboard.bytes,
                    actual,
                    candidate.report_length,
                ));
                found.keyboard = Some((ep, found_keyboard));
            }
            if let Some(found_mouse) = mouse {
                report(format_args!(
                    "xhci-driver: {place} report mouse interface={} endpoint={:#04x} report_id={:?} buttons={:?} x={:?} y={:?} wheel={:?} bytes={}\n",
                    ep.interface,
                    ep.address,
                    found_mouse.id,
                    found_mouse.buttons,
                    found_mouse.x,
                    found_mouse.y,
                    found_mouse.wheel,
                    found_mouse.bytes,
                ));
                if let Some((earlier, _)) = found.mouse {
                    report(format_args!(
                        "xhci-driver: {place} mouse on interface {} replaces interface {} (keyboard interface)\n",
                        ep.interface, earlier.interface,
                    ));
                }
                found.mouse = Some((ep, found_mouse));
            } else if let Some(unused) = layouts.mouse {
                report(format_args!(
                    "xhci-driver: {place} interface {} mouse report_id={:?} bytes={} not used\n",
                    ep.interface, unused.id, unused.bytes,
                ));
            }
            if keyboard.is_none() && mouse.is_none() {
                report(format_args!(
                    "xhci-driver: {place} interface {} report descriptor ({actual}/{} bytes) has no usable keyboard or relative mouse input\n",
                    ep.interface, candidate.report_length,
                ));
            }
            if mouse.is_none() && found.mouse.is_none() {
                // Until a pointer is found, show the descriptors that lack one.
                hex_dump(place, "report descriptor", bytes);
            }
        }
        Ok(found)
    }

    fn drop_interrupt(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        dci: u32,
        remaining: u32,
        end: u64,
    ) -> Result<u32, &'static str> {
        let last = self.prepare_drop(dci, remaining);
        if rings.issue_until(
            io,
            ports,
            self.doorbell,
            self.dma + INPUT,
            (CONFIGURE_ENDPOINT << 10) | (self.slot << 24),
            None,
            end,
        )? != self.slot
            || !self.drop_reflected(dci, last)
        {
            return Err("HID endpoint drop was not reflected in output context");
        }
        Ok(last)
    }

    fn prepare_drop(&self, dci: u32, remaining: u32) -> u32 {
        let last = hid::context_entries(remaining);
        let input = self.offset + INPUT;
        let slot_context = input + self.context_size;
        let output = self.offset + OUTPUT;
        // Preserve the controller's live Slot Context fields, changing
        // only Context Entries in the copied input slot context.
        for offset in (0..self.context_size).step_by(4) {
            dma_write(slot_context + offset, dma_read(output + offset));
        }
        dma_write(
            slot_context,
            (dma_read(output) & ((1 << 27) - 1)) | (last << 27),
        );
        dma_write(slot_context + 12, 0);
        dma_write(input, 1 << dci);
        dma_write(input + 4, 1);
        last
    }

    fn drop_reflected(&self, dci: u32, last: u32) -> bool {
        let output = self.offset + OUTPUT;
        dma_read(output) >> 27 == last
            && (dci > last || dma_read(output + u64::from(dci) * self.context_size) & 7 == 0)
    }

    fn arm_report(&self, io: &EventRegisters<'_>, index: usize, receiver: &mut ReceiveEndpoint) {
        let ring = INTERRUPT_RING + index as u64 * RING_BYTES;
        let offset = ring + receiver.cursor.index * TRB_SIZE;
        let cycle = receiver.cursor.cycle;
        if receiver.cursor.index + 1 == TRANSFER_SLOTS {
            let link = self.offset + ring + TRANSFER_SLOTS * TRB_SIZE;
            dma_write_pair(link, self.dma + ring);
            dma_write(link + 8, 0);
            dma_write(link + 12, (super::LINK << 10) | super::TOGGLE_CYCLE | cycle);
        }
        dma_write_pair(
            self.offset + offset,
            self.dma + REPORT_BUFFERS + index as u64 * REPORT_BUFFER_BYTES,
        );
        dma_write(self.offset + offset + 8, u32::from(receiver.packet));
        receiver.pending = self.dma + offset;
        receiver.cursor.advance(TRANSFER_SLOTS);
        fence(Ordering::Release);
        dma_write(
            self.offset + offset + 12,
            (NORMAL << 10) | IOC | ISP | cycle,
        );
        fence(Ordering::SeqCst);
        io.regs
            .write(self.doorbell + u64::from(self.slot) * 4, receiver.dci);
    }

    /// Keeps the device for the driver VM, which has room for one.
    fn for_guest(&self, rings: &mut Rings, major: u8, configurations: u8) -> Option<Function> {
        if rings.guest_slot != 0 {
            report(format_args!(
                "xhci-driver: {} not for the driver VM: it has another device\n",
                self.location
            ));
            return None;
        }
        rings.guest_slot = self.slot;
        Some(Function::Guest {
            major,
            configurations,
        })
    }

    /// Publish a control request; data to the device is in its place. The Setup TRB's cycle is committed last,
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
            dma_write_pair(self.offset + offset, parameter);
            dma_write(self.offset + offset + 8, status);
            if index == 0 {
                setup_control = control;
            } else {
                dma_write(self.offset + offset + 12, control);
            }

            if cursor.index + 1 == TRANSFER_SLOTS {
                let link = self.offset + TRANSFER_RING + TRANSFER_SLOTS * TRB_SIZE;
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
        dma_write(self.offset + addresses[0] + 12, setup_control);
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
        // Like Linux usb_get_descriptor: a transaction error (noise, a
        // device still settling) is retried; EP0 was reset after it.
        let mut attempt = 1;
        loop {
            match self.control(
                io,
                rings,
                ports,
                cursor,
                (u64::from(kind) << 24) | 0x0680,
                descriptor,
            ) {
                Err(EP0_TRANSACTION_ERROR) if attempt < DESCRIPTOR_ATTEMPTS => attempt += 1,
                result => return result?.ok_or("descriptor request stalled"),
            }
        }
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
        self.control_until(io, rings, ports, cursor, setup, descriptor, deadline()?)
    }

    fn start_clear_halt(
        &self,
        io: &EventRegisters<'_>,
        cursor: &mut Cursor,
        dci: u32,
    ) -> (u64, u64) {
        let address = 0x80 | u64::from(dci / 2);
        let setup = self.dma + TRANSFER_RING + cursor.index * TRB_SIZE;
        let (_, status) = self.enqueue_control(cursor, 0x0102 | (address << 32), 0);
        io.regs.write(self.doorbell + u64::from(self.slot) * 4, EP0);
        (setup, status)
    }

    #[allow(clippy::too_many_arguments)]
    fn control_until(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        cursor: &mut Cursor,
        setup: u64,
        descriptor: &mut [u8],
        end: u64,
    ) -> Result<Option<usize>, &'static str> {
        if libtoren::clock_get().map_err(|_| "clock")? >= end {
            return Err("EP0 deadline expired");
        }
        let length = descriptor.len();
        let to_host = setup & 0x80 != 0;
        if length > MAX_CONFIG_SIZE || (length == 0 && to_host) {
            return Err("invalid EP0 request length");
        }
        if !to_host {
            for (index, chunk) in descriptor.chunks(4).enumerate() {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                dma_write(
                    self.offset + DATA + index as u64 * 4,
                    u32::from_le_bytes(word),
                );
            }
        }
        let first = self.dma + TRANSFER_RING + cursor.index * TRB_SIZE;
        let (data, status) = self.enqueue_control(cursor, setup, length);
        // The request only: what the device answers can be private.
        libtoren::hwlog!(
            "slot {} control: type={:#04x} request={:#04x} value={:#06x} index={:#06x} length={length}",
            self.slot,
            setup as u8,
            (setup >> 8) as u8,
            (setup >> 16) as u16,
            (setup >> 32) as u16
        );
        io.regs.write(self.doorbell + u64::from(self.slot) * 4, EP0);

        let mut short = None;
        while libtoren::clock_get().map_err(|_| "clock")? < end {
            let Some(event) = rings.next_event(io, end)? else {
                break;
            };
            if event.kind != TRANSFER_EVENT {
                if event.kind == super::PORT_STATUS_CHANGE {
                    ports.advance(io.regs, event.port()?, true)?;
                } else {
                    report(format_args!(
                        "xhci-driver: ignoring event type {} during EP0\n",
                        event.kind
                    ));
                }
                continue;
            }
            if event.endpoint != EP0 {
                rings.defer_transfer(event)?;
                continue;
            }
            if event.slot == self.slot && event.endpoint == EP0 {
                if !matches!(event.code, SUCCESS | SHORT_PACKET) {
                    libtoren::hwlog!("slot {} control failed: code={}", self.slot, event.code);
                }
                if matches!(event.code, STALL | TRANSACTION_ERROR)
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
                        if rings.issue_until(
                            io,
                            ports,
                            self.doorbell,
                            parameter,
                            (self.slot << 24) | (EP0 << 16) | (command << 10),
                            None,
                            end,
                        )? != self.slot
                        {
                            return Err("wrong slot during EP0 recovery");
                        }
                    }
                    if event.code == TRANSACTION_ERROR {
                        report(format_args!(
                            "xhci-driver: EP0 transaction error slot={} residual={} at data={}: endpoint reset\n",
                            self.slot,
                            event.residual,
                            event.pointer == data,
                        ));
                        return Err(EP0_TRANSACTION_ERROR);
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
                    let received = if to_host { actual } else { 0 };
                    for (index, chunk) in descriptor[..received].chunks_mut(4).enumerate() {
                        let word = dma_read(self.offset + DATA + index as u64 * 4).to_le_bytes();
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

impl ActiveSlot {
    pub(super) fn arm(&mut self, io: &EventRegisters<'_>) {
        for (index, receiver) in self.receivers.iter_mut().enumerate() {
            if let Some(receiver) = receiver {
                self.retiring.interrupt[index] = Some(receiver.dci);
                self.endpoint.arm_report(io, index, receiver);
                report(format_args!(
                    "xhci-driver: {} report ring armed DCI={} slot={}\n",
                    self.endpoint.location, receiver.dci, self.endpoint.slot
                ));
            }
        }
        if let Function::Net(adapter) = &mut self.function {
            adapter.arm(io, &self.endpoint);
        }
    }

    pub(super) fn slot(&self) -> usize {
        self.endpoint.slot as usize
    }
    pub(super) fn port(&self) -> usize {
        self.port as usize
    }

    pub(super) fn has_keyboard(&self) -> bool {
        self.is_hid() && self.receivers[0].is_some()
    }

    pub(super) fn keyboard_endpoint(&self, dci: u32) -> bool {
        self.is_hid()
            && self.receivers[0]
                .as_ref()
                .is_some_and(|receiver| receiver.dci == dci)
    }

    pub(super) fn location(&self) -> Location {
        self.endpoint.location
    }

    fn is_hid(&self) -> bool {
        matches!(self.function, Function::Hid(_))
    }

    pub(super) fn is_hub(&self) -> bool {
        matches!(self.function, Function::Hub(_))
    }

    fn hub(&self) -> Option<&Hub> {
        match &self.function {
            Function::Hub(hub) => Some(hub),
            Function::Hid(_) | Function::Net(_) | Function::Guest { .. } => None,
        }
    }

    fn hub_mut(&mut self) -> Option<&mut Hub> {
        match &mut self.function {
            Function::Hub(hub) => Some(hub),
            Function::Hid(_) | Function::Net(_) | Function::Guest { .. } => None,
        }
    }

    pub(super) fn complete_report(
        &mut self,
        io: &EventRegisters<'_>,
        event: Event,
        exercise_timeout: bool,
    ) -> Result<bool, &'static str> {
        if self.retiring_requested {
            return Ok(false);
        }
        if event.endpoint == EP0 {
            self.complete_recovery_control(event)?;
            return Ok(false);
        }
        let dma = self.endpoint.dma;
        if let Some(receiver) = self
            .receivers
            .iter_mut()
            .enumerate()
            .find_map(|(index, entry)| {
                let receiver = entry.as_mut()?;
                let ring = dma + INTERRUPT_RING + index as u64 * RING_BYTES;
                (receiver.dci == event.endpoint
                    && stopped_transfer(
                        receiver.stopped_pending,
                        ring..ring + RING_BYTES,
                        event.pointer,
                        event.code,
                    ))
                .then_some(receiver)
            })
        {
            if receiver.stopped_pending != Some(event.pointer) {
                report(format_args!(
                    "xhci-driver: DCI={} stop event code {} at {:#x}, armed {:#x}\n",
                    receiver.dci,
                    event.code,
                    event.pointer,
                    receiver.stopped_pending.unwrap_or(0)
                ));
            }
            receiver.stopped_pending = None;
            return Ok(false);
        }
        let Some((index, receiver)) =
            self.receivers
                .iter_mut()
                .enumerate()
                .find_map(|(index, entry)| {
                    let receiver = entry.as_mut()?;
                    (event.endpoint == receiver.dci
                        && event.pointer == receiver.pending
                        && receiver.repair.is_none())
                    .then_some((index, receiver))
                })
        else {
            return Err("unexpected HID transfer completion");
        };
        if matches!(event.code, STALL | BABBLE | TRANSACTION_ERROR) {
            receiver.repair = Some(Recovery {
                end: None,
                step: RecoveryStep::Start { code: event.code },
            });
            return Ok(false);
        }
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
        let buffer = self.endpoint.offset + REPORT_BUFFERS + index as u64 * REPORT_BUFFER_BYTES;
        if let Function::Hub(hub) = &mut self.function {
            // Status change bitmap: which ports to read (`hub::service`).
            let bitmap = dma_read(buffer).to_le_bytes();
            hub.note_changes(&bitmap[..length.min(bitmap.len())]);
            receiver.reports = receiver.reports.saturating_add(1);
            self.endpoint.arm_report(io, index, receiver);
            return Ok(false);
        }
        if let Function::Net(adapter) = &mut self.function {
            adapter.notice(dma_read(buffer).to_le_bytes(), length);
            receiver.reports = receiver.reports.saturating_add(1);
            self.endpoint.arm_report(io, index, receiver);
            return Ok(false);
        }
        let Function::Hid(layouts) = &self.function else {
            return Err("hub slot without hub state");
        };
        let layouts = layouts[index];
        let input = match (index, length) {
            _ if layouts.active() => {
                let mut bytes = [0; report::MAX_REPORT_BYTES];
                let length = length.min(bytes.len());
                for (word, chunk) in bytes[..length].chunks_mut(4).enumerate() {
                    let value = dma_read(buffer + word as u64 * 4).to_le_bytes();
                    chunk.copy_from_slice(&value[..chunk.len()]);
                }
                let bytes = &bytes[..length];
                // Reports of other IDs (digitizer, media keys) are ignored.
                if let Some(report) = layouts.keyboard.and_then(|k| k.extract(bytes)) {
                    self.keyboard_report = Some(report);
                    Some(report.modifiers != 0 || report.keys != [0; 6])
                } else if let Some((report, wheel)) = layouts.mouse.and_then(|m| m.extract(bytes)) {
                    self.mouse_report = Some((report, wheel));
                    Some(report.buttons != 0 || report.x != 0 || report.y != 0 || wheel != 0)
                } else {
                    // Diagnostics: the first reports nothing decodes (a
                    // digitizer, vendor data) show what the device sends.
                    if self.unmatched_reports < UNMATCHED_REPORT_LOG {
                        self.unmatched_reports += 1;
                        report(format_args!(
                            "xhci-driver: {} DCI={} undecoded report {}/{UNMATCHED_REPORT_LOG} length={length}\n",
                            self.endpoint.location, receiver.dci, self.unmatched_reports
                        ));
                        hex_dump(
                            self.endpoint.location,
                            "undecoded report",
                            &bytes[..length.min(32)],
                        );
                    }
                    None
                }
            }
            (0, 8) => {
                let first = dma_read(buffer).to_le_bytes();
                let second = dma_read(buffer + 4).to_le_bytes();
                let report = hid::keyboard_report([
                    first[0], first[1], first[2], first[3], second[0], second[1], second[2],
                    second[3],
                ]);
                // ErrorRollOver keeps the previous key state (HID 1.11, 8.4).
                if report.is_some() {
                    self.keyboard_report = report;
                }
                report.map(|report| report.modifiers != 0 || report.keys != [0; 6])
            }
            (1, 3..) => {
                let [buttons, x, y, wheel] = dma_read(buffer).to_le_bytes();
                let report = hid::mouse_report([buttons, x, y]);
                // Boot mice may append a wheel byte (as Linux usbmouse reads).
                let wheel = if length >= 4 { wheel as i8 } else { 0 };
                self.mouse_report = Some((report, wheel));
                Some(report.buttons != 0 || report.x != 0 || report.y != 0)
            }
            _ => None,
        };
        if let Some(input) = input {
            receiver.input_seen |= input;
            receiver.reports = receiver.reports.saturating_add(1);
        }
        if exercise_timeout && self.port == 5 && index == 1 && input == Some(true) {
            // The fixture leaves one real EP0 request logically pending.
            // Its completion is consumed but held from the state machine.
            let end = super::hid_deadline()?;
            let (setup, status) =
                self.endpoint
                    .start_clear_halt(io, &mut self.transfer, receiver.dci);
            receiver.repair = Some(Recovery {
                end: Some(end),
                step: RecoveryStep::WaitClear {
                    setup,
                    status,
                    hold_for_probe: true,
                },
            });
            self.repair_index = Some(index);
            report(format_args!("xhci-driver: mouse recovery wait injected\n"));
        } else {
            self.endpoint.arm_report(io, index, receiver);
        }
        Ok(input == Some(true))
    }

    fn complete_recovery_control(&mut self, event: Event) -> Result<(), &'static str> {
        let repair = self
            .repair_index
            .and_then(|index| self.receivers[index].as_mut())
            .and_then(|receiver| receiver.repair.as_mut())
            .ok_or("unexpected recovery EP0 event")?;
        repair.step = repair
            .step
            .on_control(event.pointer, event.code, event.residual)
            .ok_or("HID CLEAR_FEATURE(ENDPOINT_HALT) failed")?;
        if matches!(repair.step, RecoveryStep::Prepared { .. }) {
            repair.end = None;
        }
        Ok(())
    }

    pub(super) fn take_keyboard_report(&mut self) -> Option<hid::KeyboardReport> {
        self.keyboard_report.take()
    }

    pub(super) fn take_mouse_report(&mut self) -> Option<(hid::MouseReport, i8)> {
        self.mouse_report.take()
    }

    pub(super) fn queue_retirement(&mut self) {
        self.retiring_requested = true;
    }

    pub(super) fn retiring(&self) -> bool {
        self.retiring_requested
    }

    pub(super) fn note_disable_timeout(&mut self) {
        self.disable_timeouts = self.disable_timeouts.saturating_add(1);
    }

    pub(super) fn disable_exhausted(&self) -> bool {
        self.disable_timeouts >= 2
    }

    pub(super) fn held_probe(&self) -> bool {
        self.receivers.iter().flatten().any(|receiver| {
            matches!(
                receiver.repair,
                Some(Recovery {
                    step: RecoveryStep::WaitClear {
                        hold_for_probe: true,
                        ..
                    },
                    ..
                })
            )
        })
    }

    pub(super) fn next_recovery_deadline(&self) -> Option<u64> {
        if self.retiring_requested {
            return None;
        }
        self.receivers
            .iter()
            .flatten()
            .filter_map(|receiver| {
                receiver
                    .repair
                    .and_then(|repair| repair.step.active_deadline(repair.end))
            })
            .min()
    }

    pub(super) fn advance_recovery(
        &mut self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
    ) -> Result<(), &'static str> {
        let Some(index) = self.repair_index.or_else(|| {
            self.receivers.iter().position(|receiver| {
                receiver
                    .as_ref()
                    .is_some_and(|receiver| receiver.repair.is_some())
            })
        }) else {
            return Ok(());
        };
        self.repair_index = Some(index);
        let bulk = match &self.function {
            Function::Net(adapter) => adapter.contexts(),
            _ => 0,
        };
        let remaining = self
            .receivers
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index)
            .filter_map(|(_, receiver)| receiver.as_ref())
            .fold(1 | bulk, |mask, receiver| mask | (1 << receiver.dci));
        let receiver = self.receivers[index]
            .as_mut()
            .ok_or("missing HID receiver during recovery")?;
        let repair = receiver
            .repair
            .as_mut()
            .ok_or("missing HID recovery state")?;
        let target = (self.endpoint.slot << 24) | (receiver.dci << 16);
        if let RecoveryStep::Start { code } = repair.step {
            if !rings.runtime_command_ready() {
                return Ok(());
            }
            let port = self.port as usize;
            let status = ports.advance(io.regs, port, false)?;
            if status & super::CONNECTED == 0 || !matches!(ports.states[port - 1], PortState::Ready)
            {
                return Err("HID port is no longer ready");
            }
            if !self
                .recovery
                .allow(libtoren::clock_get().map_err(|_| "clock")?)
            {
                let entries = self.endpoint.prepare_drop(receiver.dci, remaining);
                let end = super::hid_deadline()?;
                rings.submit_runtime(
                    io,
                    self.endpoint.doorbell,
                    self.endpoint.slot,
                    self.endpoint.dma + INPUT,
                    (CONFIGURE_ENDPOINT << 10) | (self.endpoint.slot << 24),
                    end,
                )?;
                repair.end = Some(end);
                repair.step = RecoveryStep::WaitDrop { entries };
                return Ok(());
            }
            let context = self.endpoint.offset
                + OUTPUT
                + u64::from(receiver.dci) * self.endpoint.context_size;
            let command = match dma_read(context) & 7 {
                2 => Some(RESET_ENDPOINT),
                3 => None,
                1 if code == TRANSACTION_ERROR => Some(STOP_ENDPOINT),
                _ => return Err("HID endpoint state does not permit recovery"),
            };
            let clear_halt = code == STALL;
            if let Some(command) = command {
                let end = super::hid_deadline()?;
                rings.submit_runtime(
                    io,
                    self.endpoint.doorbell,
                    self.endpoint.slot,
                    0,
                    target | (command << 10),
                    end,
                )?;
                if command == STOP_ENDPOINT {
                    receiver.stopped_pending = Some(receiver.pending);
                }
                repair.end = Some(end);
                repair.step = RecoveryStep::WaitStop { clear_halt };
                return Ok(());
            }
            repair.step = RecoveryStep::Prepared { clear_halt };
        }
        if let RecoveryStep::Prepared { clear_halt } = repair.step {
            if clear_halt {
                repair.end = Some(super::hid_deadline()?);
                let (setup, status) =
                    self.endpoint
                        .start_clear_halt(io, &mut self.transfer, receiver.dci);
                repair.step = RecoveryStep::WaitClear {
                    setup,
                    status,
                    hold_for_probe: false,
                };
            } else if rings.runtime_command_ready() {
                let next = (self.endpoint.dma
                    + INTERRUPT_RING
                    + index as u64 * RING_BYTES
                    + receiver.cursor.index * TRB_SIZE)
                    | u64::from(receiver.cursor.cycle);
                let end = super::hid_deadline()?;
                rings.submit_runtime(
                    io,
                    self.endpoint.doorbell,
                    self.endpoint.slot,
                    next,
                    target | (SET_DEQUEUE << 10),
                    end,
                )?;
                repair.end = Some(end);
                repair.step = RecoveryStep::WaitDequeue;
            }
        }
        Ok(())
    }

    pub(super) fn recovery_command_complete(
        &mut self,
        io: &EventRegisters<'_>,
    ) -> Result<(), &'static str> {
        let index = self.repair_index.ok_or("missing recovery command owner")?;
        let receiver = self.receivers[index]
            .as_mut()
            .ok_or("missing recovery receiver")?;
        let repair = receiver
            .repair
            .as_mut()
            .ok_or("missing recovery command state")?;
        match repair
            .step
            .on_command()
            .ok_or("unexpected HID recovery command completion")?
        {
            CommandProgress::Continue(step) => {
                repair.step = step;
                repair.end = None;
            }
            CommandProgress::Rearm => {
                // The Stop's transfer event, if any, precedes its command completion, so a
                // Stop that drew none (DOS-158) must not leave a stale expectation behind.
                receiver.stopped_pending = None;
                receiver.repair = None;
                self.repair_index = None;
                self.endpoint.arm_report(io, index, receiver);
            }
            CommandProgress::Drop { entries } => {
                if !self.endpoint.drop_reflected(receiver.dci, entries) {
                    return Err("HID endpoint drop was not reflected in output context");
                }
                self.receivers[index] = None;
                self.repair_index = None;
            }
        }
        Ok(())
    }

    pub(super) fn submit_disable(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        end: u64,
    ) -> Result<(), &'static str> {
        rings.submit_runtime(
            io,
            self.endpoint.doorbell,
            self.endpoint.slot,
            0,
            (DISABLE_SLOT << 10) | (self.endpoint.slot << 24),
            end,
        )
    }

    pub(super) fn retired(self, rings: &mut Rings) {
        self.report_totals();
        rings.discard_slot_transfers(self.endpoint.slot);
        dma_write_pair(DCBAA + 8 * u64::from(self.endpoint.slot), 0);
    }

    fn report_totals(&self) {
        for receiver in self.receivers.iter().flatten() {
            report(format_args!(
                "xhci-driver: {} DCI={} reports received={} input={}\n",
                self.endpoint.location, receiver.dci, receiver.reports, receiver.input_seen
            ));
        }
    }

    pub(super) fn disable(
        self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        end: u64,
    ) -> Result<(), &'static str> {
        let slot = self.endpoint.slot;
        self.report_totals();
        if rings.issue_until(
            io,
            ports,
            self.endpoint.doorbell,
            0,
            (DISABLE_SLOT << 10) | (slot << 24),
            Some(self.retiring),
            end,
        )? != slot
        {
            return Err("disable completion for wrong slot");
        }
        rings.discard_slot_transfers(slot);
        dma_write_pair(DCBAA + 8 * u64::from(slot), 0);
        Ok(())
    }
}
