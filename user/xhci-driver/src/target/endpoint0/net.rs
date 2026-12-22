// SPDX-License-Identifier: MIT OR Apache-2.0
//! A USB network adapter (`crate::ecm`) as a link of `net-service` (`../../../../net-link.rs`,
//! docs/NETWORK.md). This driver moves whole frames between the adapter's bulk endpoints and the
//! two shared objects of the link. It never looks into a frame.
//!
//! The first adapter is used. Its rings and frame buffers are one DMA range (`NET_DMA_OFFSET`)
//! that is allocated at start, because DMA memory cannot be added later.

use super::super::{
    EventRegisters, LINK, NET_DMA_OFFSET, PAGE, Rings, RootPorts, SUCCESS, TOGGLE_CYCLE, TRB_SIZE,
    clock_get, dma_write, dma_write_pair, net_link as nl, report,
};
use super::{
    ActiveSlot, BulkEndpoint, Endpoint0, Function, IOC, NORMAL, SHORT_PACKET, storage::dma_pointer,
};
use crate::descriptor::{CONFIG_HEADER_SIZE, InterruptIn, MAX_CONFIG_SIZE, configuration_length};
use crate::ecm;
use crate::layout::Cursor;
use core::sync::atomic::{Ordering, fence};
use libtoren::wire::{HEADER_SIZE, Packet, header};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, flags, mem_create,
    rights,
};

/// TRBs per ring, the last one the Link TRB.
const RING_ENTRIES: u64 = 16;
const RING_SLOTS: u64 = RING_ENTRIES - 1;
const OUT_RING: u64 = 0;
const IN_RING: u64 = RING_ENTRIES * TRB_SIZE;
/// Frame buffers after the ring page. A power of two, so no buffer crosses a 64 KiB boundary,
/// and a multiple of every bulk packet size, so a longer frame cannot babble.
const BUFFER_BYTES: u64 = 2048;
const IN_BUFFERS: u64 = 8;
const OUT_BUFFERS: u64 = 6;
const IN_DATA: u64 = PAGE;
const OUT_DATA: u64 = IN_DATA + IN_BUFFERS * BUFFER_BYTES;
pub(in crate::target) const DMA_PAGES: u32 =
    ((OUT_DATA + OUT_BUFFERS * BUFFER_BYTES) / PAGE) as u32;
// One DMA allocation is a power of two (docs/ABI.md, 29).
const _: () = assert!(DMA_PAGES.is_power_of_two());
/// Transfers that can end while a command or a control transfer is waited for.
pub(in crate::target) const TRANSFERS: usize = (IN_BUFFERS + OUT_BUFFERS) as usize;
const _: () = assert!(IN_BUFFERS < RING_SLOTS && OUT_BUFFERS < RING_SLOTS);
// One byte more than a frame: see `Adapter::transmit`.
const _: () = assert!((nl::FRAME_MAX as u64) < BUFFER_BYTES);

/// Our object of the link, and the service's. Nothing else lies in the 64 MiB behind the latter:
/// an object can be 48 MiB (docs/ABI.md).
const MINE_VA: u64 = 0x3500_0000;
const THEIRS_VA: u64 = 0x3800_0000;

/// The longest a call may hold up the keyboard.
const CALL_NS: u64 = 200_000_000;
/// The pause after a failed attempt, doubled each time up to the second number.
const RETRY_NS: u64 = 1_000_000_000;
const RETRY_MAX_NS: u64 = 64_000_000_000;
/// The service has taken no frame for this long although some wait: it was started again and
/// does not know this link.
const SILENCE_NS: u64 = 3_000_000_000;

/// A configured adapter.
pub(in crate::target) struct Adapter {
    out_dci: u32,
    in_dci: u32,
    out_packet: u16,
    mtu: u16,
    mac: [u8; 6],
    carrier: bool,
    /// Where the next transfer goes, and which one ends next.
    input: Cursor,
    input_done: Cursor,
    output: Cursor,
    output_done: Cursor,
    /// The buffer of the transfer that ends next, and of the next one to send.
    received: u8,
    sent: u8,
    in_flight: u8,
}

impl Endpoint0 {
    /// Look for a standard network adapter in the device's configurations. `buffer` holds the
    /// first one, `length` bytes, and is overwritten. `None`: not such an adapter.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn configure_network(
        &self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        transfer: &mut Cursor,
        major: u8,
        configurations: u8,
        buffer: &mut [u8; MAX_CONFIG_SIZE],
        mut length: usize,
    ) -> Result<Option<(Adapter, Option<InterruptIn>)>, &'static str> {
        let place = self.location;
        let mut found = None;
        for index in 0..configurations.min(ecm::MAX_CONFIGURATIONS) {
            if index > 0 {
                let request = ecm::get_configuration(index);
                let header = &mut buffer[..CONFIG_HEADER_SIZE];
                if self.control(io, rings, ports, transfer, request, header)?
                    != Some(CONFIG_HEADER_SIZE)
                {
                    continue;
                }
                let Some(total) = configuration_length(buffer) else {
                    continue;
                };
                let whole = &mut buffer[..total];
                if self.control(io, rings, ports, transfer, request, whole)? != Some(total) {
                    continue;
                }
                length = total;
            }
            found = ecm::ecm(&buffer[..length], major, self.speed);
            if found.is_some() {
                break;
            }
        }
        let Some(info) = found else {
            if configurations > ecm::MAX_CONFIGURATIONS {
                report(format_args!(
                    "xhci-driver: {place} has {configurations} configurations, only the first {} were tried\n",
                    ecm::MAX_CONFIGURATIONS,
                ));
            }
            return Ok(None);
        };
        if rings.network_slot != 0 {
            report(format_args!(
                "xhci-driver: {place} network adapter skipped: another one is in use\n"
            ));
            return Ok(None);
        }

        let mut string = [0; ecm::MAC_STRING_SIZE];
        let languages = self.control(
            io,
            rings,
            ports,
            transfer,
            ecm::GET_LANGUAGES,
            &mut string[..4],
        )?;
        let language = if languages == Some(4) {
            u16::from_le_bytes([string[2], string[3]])
        } else {
            ecm::ENGLISH
        };
        let request = ecm::get_string(info.mac_string, language);
        let read = self.control(io, rings, ports, transfer, request, &mut string)?;
        let Some(mac) = read.and_then(|length| ecm::mac_address(&string[..length])) else {
            report(format_args!(
                "xhci-driver: {place} network adapter skipped: no usable address\n"
            ));
            return Ok(None);
        };

        rings.network_slot = self.slot;
        for offset in (NET_DMA_OFFSET..NET_DMA_OFFSET + PAGE).step_by(4) {
            dma_write(offset, 0);
        }
        let output = BulkEndpoint {
            address: info.bulk_out,
            packet: info.out_packet,
            ring: self.net_dma + OUT_RING,
        };
        let input = BulkEndpoint {
            address: info.bulk_in,
            packet: info.in_packet,
            ring: self.net_dma + IN_RING,
        };
        self.configure_bulk_pair(
            io,
            rings,
            ports,
            transfer,
            info.configuration,
            [output, input],
            info.notify,
        )?;
        self.control(
            io,
            rings,
            ports,
            transfer,
            ecm::set_interface(info.data, info.alternate),
            &mut [],
        )?
        .ok_or("SET_INTERFACE stalled")?;
        // Optional in the standard. An adapter without it passes these frames anyway.
        let filter = ecm::set_packet_filter(info.control);
        let filtered = self
            .control(io, rings, ports, transfer, filter, &mut [])?
            .is_some();
        report(format_args!(
            "xhci-driver: {place} network adapter (CDC-ECM) configuration={} data interface={}/{} bulk in={:#04x}/{} out={:#04x}/{} notify={} filter={filtered} mtu={}\n",
            info.configuration,
            info.data,
            info.alternate,
            info.bulk_in,
            info.in_packet,
            info.bulk_out,
            info.out_packet,
            info.notify.is_some(),
            info.mtu(),
        ));
        Ok(Some((
            Adapter {
                out_dci: output.dci(),
                in_dci: input.dci(),
                out_packet: info.out_packet,
                mtu: info.mtu() as u16,
                mac,
                // Many adapters only report changes, and some nothing at all.
                carrier: true,
                input: Cursor::new(),
                input_done: Cursor::new(),
                output: Cursor::new(),
                output_done: Cursor::new(),
                received: 0,
                sent: 0,
                in_flight: 0,
            },
            info.notify,
        )))
    }

    /// Put one transfer on a ring. The doorbell is the caller's.
    fn enqueue_frame(&self, ring: u64, cursor: &mut Cursor, buffer: u64, length: u32) {
        let trb = NET_DMA_OFFSET + ring + cursor.index * TRB_SIZE;
        dma_write_pair(trb, self.net_dma + buffer);
        dma_write(trb + 8, length);
        if cursor.index + 1 == RING_SLOTS {
            let link = NET_DMA_OFFSET + ring + RING_SLOTS * TRB_SIZE;
            dma_write_pair(link, self.net_dma + ring);
            dma_write(link + 8, 0);
            dma_write(link + 12, (LINK << 10) | TOGGLE_CYCLE | cursor.cycle);
        }
        fence(Ordering::Release);
        dma_write(trb + 12, (NORMAL << 10) | IOC | cursor.cycle);
        cursor.advance(RING_SLOTS);
    }

    fn ring_doorbell(&self, io: &EventRegisters<'_>, dci: u32) {
        fence(Ordering::SeqCst);
        io.regs.write(self.doorbell + u64::from(self.slot) * 4, dci);
    }
}

impl Adapter {
    pub(super) fn owns(&self, dci: u32) -> bool {
        dci == self.in_dci || dci == self.out_dci
    }

    /// The bulk endpoints as bits of an input context.
    pub(super) fn contexts(&self) -> u32 {
        (1 << self.in_dci) | (1 << self.out_dci)
    }

    pub(super) fn arm(&mut self, io: &EventRegisters<'_>, endpoint: &Endpoint0) {
        for buffer in 0..IN_BUFFERS {
            self.arm_buffer(endpoint, buffer);
        }
        endpoint.ring_doorbell(io, self.in_dci);
    }

    fn arm_buffer(&mut self, endpoint: &Endpoint0, buffer: u64) {
        endpoint.enqueue_frame(
            IN_RING,
            &mut self.input,
            IN_DATA + buffer * BUFFER_BYTES,
            BUFFER_BYTES as u32,
        );
    }

    /// The interrupt endpoint reported something: `first` is its first four bytes.
    pub(super) fn notice(&mut self, first: [u8; 4], length: usize) {
        if let Some(up) = ecm::connection(first, length)
            && up != self.carrier
        {
            self.carrier = up;
            report(format_args!(
                "xhci-driver: network adapter: {}\n",
                if up { "connected" } else { "no cable" }
            ));
        }
    }

    /// A bulk transfer ended. A received frame goes to `ring`, or is dropped when there is none
    /// or it is full, as a network may.
    fn complete(
        &mut self,
        io: &EventRegisters<'_>,
        endpoint: &Endpoint0,
        event: &super::Event,
        ring: Option<&mut nl::Ring>,
    ) -> Result<Result<(), nl::Broken>, &'static str> {
        let inbound = event.endpoint == self.in_dci;
        let (start, done) = if inbound {
            (IN_RING, &mut self.input_done)
        } else {
            (OUT_RING, &mut self.output_done)
        };
        if !matches!(event.code, SUCCESS | SHORT_PACKET) {
            report(format_args!(
                "xhci-driver: network transfer failed endpoint={} code={}\n",
                event.endpoint, event.code
            ));
            return Err("network adapter failed or was unplugged");
        }
        if event.pointer != endpoint.net_dma + start + done.index * TRB_SIZE {
            return Err("unexpected network transfer completion");
        }
        done.advance(RING_SLOTS);
        if !inbound {
            self.in_flight = self
                .in_flight
                .checked_sub(1)
                .ok_or("network transfer completed twice")?;
            return Ok(Ok(()));
        }
        let buffer = u64::from(self.received);
        self.received = ((buffer + 1) % IN_BUFFERS) as u8;
        let length = BUFFER_BYTES.saturating_sub(u64::from(event.residual)) as usize;
        let mut result = Ok(());
        if let Some(ring) = ring
            && (nl::HEADER..=nl::FRAME_MAX).contains(&length)
        {
            fence(Ordering::Acquire);
            // SAFETY: the buffer lies in the mapped DMA range and is `BUFFER_BYTES` long. Its
            // transfer has ended, so the controller writes it no more until it is armed again
            // below, after this slice is gone.
            let frame = unsafe {
                core::slice::from_raw_parts(
                    dma_pointer(NET_DMA_OFFSET + IN_DATA + buffer * BUFFER_BYTES),
                    length,
                )
            };
            result = ring.send(frame).map(|_| ());
        }
        self.arm_buffer(endpoint, buffer);
        endpoint.ring_doorbell(io, self.in_dci);
        Ok(result)
    }

    /// Send what waits in the link, as long as buffers are free.
    fn transmit(
        &mut self,
        io: &EventRegisters<'_>,
        endpoint: &Endpoint0,
        ring: &mut nl::Ring,
    ) -> Result<(), nl::Broken> {
        let mut queued = false;
        let mut result = Ok(());
        while u64::from(self.in_flight) < OUT_BUFFERS {
            let buffer = OUT_DATA + u64::from(self.sent) * BUFFER_BYTES;
            let start = dma_pointer(NET_DMA_OFFSET + buffer);
            // SAFETY: the buffer lies in the mapped DMA range and is longer than `FRAME_MAX`.
            // No transfer uses it: buffers go in turn, and fewer than all are in flight.
            let frame = unsafe { &mut *start.cast::<[u8; nl::FRAME_MAX]>() };
            let mut length = match ring.receive(frame) {
                Ok(Some(length)) => length,
                Ok(None) => break,
                Err(broken) => {
                    result = Err(broken);
                    break;
                }
            };
            // A frame ends with a packet that is not full. The standard's empty packet confuses
            // some adapters, so Linux sends one more byte instead, which the length in the IP
            // header leaves out. Same here.
            if length.is_multiple_of(usize::from(self.out_packet)) {
                // SAFETY: `length <= FRAME_MAX < BUFFER_BYTES`.
                unsafe { start.add(length).write(0) };
                length += 1;
            }
            endpoint.enqueue_frame(OUT_RING, &mut self.output, buffer, length as u32);
            self.sent = ((u64::from(self.sent) + 1) % OUT_BUFFERS) as u8;
            self.in_flight += 1;
            queued = true;
        }
        if queued {
            endpoint.ring_doorbell(io, self.out_dci);
        }
        result
    }
}

impl ActiveSlot {
    pub(in crate::target) fn network_endpoint(&self, dci: u32) -> bool {
        matches!(&self.function, Function::Net(adapter) if adapter.owns(dci))
    }

    /// A bulk transfer of the network adapter ended.
    pub(in crate::target) fn complete_network(
        &mut self,
        io: &EventRegisters<'_>,
        event: &super::Event,
        link: &mut Option<Link>,
    ) -> Result<(), &'static str> {
        if self.retiring_requested {
            return Ok(());
        }
        let Function::Net(adapter) = &mut self.function else {
            return Err("network transfer on another device");
        };
        let mut attached = link.as_mut().and_then(|link| link.attached.as_mut());
        let ring = attached.as_mut().map(|attached| &mut attached.ring);
        if adapter.complete(io, &self.endpoint, event, ring)?.is_err()
            && let Some(attached) = attached
        {
            attached.broken = true;
        }
        Ok(())
    }
}

/// The connection to `net-service`.
pub(in crate::target) struct Link {
    service: Endpoint,
    wake: Notification,
    attached: Option<Attached>,
    /// Slot and address of the adapter it was made for.
    adapter: Option<(u32, [u8; 6])>,
    retry: u64,
    /// The pause after the last failed attempt, 0 when none has failed.
    pause: u64,
}

struct Attached {
    ring: nl::Ring,
    bell: OwnedHandle,
    carrier: Option<bool>,
    broken: bool,
    /// The service's counter while frames wait for it, and since when it stands still.
    silence: Option<(u32, u64)>,
    _mine: OwnedHandle,
    _theirs: OwnedHandle,
}

impl Drop for Attached {
    fn drop(&mut self) {
        unmap();
    }
}

fn unmap() {
    // SAFETY: only the ring used these ranges, and it is gone or never existed. Pages that are
    // not mapped are skipped.
    unsafe {
        let _ = libtoren::mem_unmap(libtoren::window(MINE_VA), nl::BYTES as u64);
        let _ = libtoren::mem_unmap(libtoren::window(THEIRS_VA), nl::BYTES as u64);
    }
}

impl Link {
    /// `wake` is this driver's one notification.
    pub(in crate::target) fn new(service: Handle, wake: Notification) -> Self {
        Self {
            service: Endpoint(service),
            wake,
            attached: None,
            adapter: None,
            retry: 0,
            pause: 0,
        }
    }

    /// Attach or detach as adapters come and go, and send what the service wants sent. Lowers
    /// `end` to the time it wants to be called again.
    #[inline(never)]
    pub(in crate::target) fn service(
        &mut self,
        io: &EventRegisters<'_>,
        slots: &mut [Option<ActiveSlot>; super::MAX_SLOTS],
        now: u64,
        end: &mut u64,
    ) {
        let found = slots
            .iter_mut()
            .flatten()
            .filter(|slot| !slot.retiring_requested)
            .find_map(|slot| match &mut slot.function {
                Function::Net(adapter) => Some((&slot.endpoint, adapter)),
                _ => None,
            });
        let key = found
            .as_ref()
            .map(|(endpoint, adapter)| (endpoint.slot, adapter.mac));
        if key != self.adapter {
            if self.attached.take().is_some() {
                let _ = self.call(nl::DETACH, &[], None);
            }
            self.adapter = key;
            self.retry = 0;
            self.pause = 0;
        }
        let Some((endpoint, adapter)) = found else {
            return;
        };
        if self.attached.is_none() {
            if now < self.retry {
                *end = (*end).min(self.retry);
                return;
            }
            match self.attach(adapter) {
                Ok(attached) => {
                    self.attached = Some(attached);
                    self.pause = 0;
                }
                Err(error) => {
                    unmap();
                    // One line, not one per try.
                    if self.pause == 0 {
                        report(format_args!(
                            "xhci-driver: network service does not take the adapter: {error:?}\n"
                        ));
                    }
                    self.pause = (self.pause * 2).clamp(RETRY_NS, RETRY_MAX_NS);
                    self.retry = now.saturating_add(self.pause);
                    *end = (*end).min(self.retry);
                    return;
                }
            }
        }
        let Some(attached) = &mut self.attached else {
            return;
        };
        if attached.carrier != Some(adapter.carrier) {
            attached.carrier = Some(adapter.carrier);
            attached.ring.set_carrier(adapter.carrier);
        }
        attached.broken |= adapter.transmit(io, endpoint, &mut attached.ring).is_err();
        if attached.ring.take_signal() {
            attached.broken |= Notification(attached.bell.handle())
                .signal(nl::SIGNAL)
                .is_err();
        }
        attached.silence = attached.ring.untaken().map(|taken| match attached.silence {
            Some((before, since)) if before == taken => (taken, since),
            _ => (taken, now),
        });
        if let Some((_, since)) = attached.silence {
            let limit = since.saturating_add(SILENCE_NS);
            attached.broken |= now >= limit;
            *end = (*end).min(limit);
        }
        if attached.broken {
            report(format_args!(
                "xhci-driver: network service lost, connecting again\n"
            ));
            self.attached = None;
            self.retry = now;
            *end = now;
        }
    }

    fn attach(&self, adapter: &Adapter) -> Result<Attached, Error> {
        let mine = mem_create(nl::PAGES)?;
        // SAFETY: the range is reserved for our object and free: the previous link is gone.
        unsafe { libtoren::mem_map_object(mine.handle(), libtoren::window(MINE_VA), true)? };
        let mut request = [0; nl::ATTACH_BYTES];
        request[..6].copy_from_slice(&adapter.mac);
        request[6..8].copy_from_slice(&nl::ETHERNET.to_le_bytes());
        request[8..].copy_from_slice(&u32::from(adapter.mtu).to_le_bytes());
        let share = |handle: Handle, rights| handle.derive(rights, flags::TRANSFERABLE);
        let caps = [
            share(mine.handle(), rights::READ | rights::MAP)?,
            share(self.wake.0, rights::SEND)?,
        ];
        let (Some(theirs), Some(bell)) = self.call(nl::ATTACH, &request, Some(caps))? else {
            return Err(Error::InvalidArgument);
        };
        // SAFETY: the range is reserved for the service's object (see `THEIRS_VA`) and free.
        let pages = unsafe {
            libtoren::mem_map_object(theirs.handle(), libtoren::window(THEIRS_VA), false)?
        };
        if pages != nl::PAGES {
            // SAFETY: just mapped, and nothing uses it.
            let _ = unsafe { libtoren::mem_unmap(libtoren::window(THEIRS_VA), pages * PAGE) };
            return Err(Error::InvalidArgument);
        }
        // SAFETY: both objects are mapped, `BYTES` long, and unmapped only after the ring is
        // gone.
        let ring = unsafe {
            nl::Ring::new(
                libtoren::window(MINE_VA) as *mut u8,
                libtoren::window(THEIRS_VA) as *const u8,
            )
        };
        Ok(Attached {
            ring,
            bell,
            carrier: None,
            broken: false,
            silence: None,
            _mine: mine,
            _theirs: theirs,
        })
    }

    /// One call to the service: the two capabilities of an answer to `ATTACH`.
    #[allow(clippy::type_complexity)]
    fn call(
        &self,
        op: u32,
        payload: &[u8],
        caps: Option<[OwnedHandle; 2]>,
    ) -> Result<(Option<OwnedHandle>, Option<OwnedHandle>), Error> {
        let mut buffer = [0; HEADER_SIZE + nl::ATTACH_BYTES];
        let length = header(&mut buffer, nl::PROTOCOL, nl::VERSION, op, 0, payload.len())
            .map_err(|_| Error::InvalidArgument)?;
        buffer[HEADER_SIZE..length].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer)?;
        message.set_len(length)?;
        for cap in caps.iter().flatten() {
            message.push_cap(cap.handle())?;
        }
        let end = clock_get()?.saturating_add(CALL_NS);
        self.service.call(&mut message, Deadline::At(end))?;
        let mut received = message.caps().map(OwnedHandle::from_received);
        let answer = (received.next(), received.next());
        received.for_each(drop);
        match Packet::decode(message.bytes()) {
            Ok(p)
                if (p.protocol, p.version, p.op) == (nl::PROTOCOL, nl::VERSION, nl::OK)
                    && p.payload.is_empty() =>
            {
                Ok(answer)
            }
            Ok(p) if p.op == nl::FAILURE && p.payload == nl::ERR_BUSY.to_le_bytes() => {
                Err(Error::WouldBlock)
            }
            _ => Err(Error::InvalidArgument),
        }
    }
}
