// SPDX-License-Identifier: MIT OR Apache-2.0
//! One USB device for the driver VM (`crate::forward`, `../../../../usb-link.rs`, docs/DRIVER_VM.md): the
//! controller's side. The guest's transfers go through buffers of this driver; no address of the guest's ever
//! reaches the controller. The rings and buffers are one DMA range (`USB_DMA_OFFSET`) that is allocated at start,
//! because DMA memory cannot be added later.

use super::super::{
    Event, EventRegisters, LINK, PAGE, Rings, RootPorts, SUCCESS, TOGGLE_CYCLE, TRB_SIZE,
    USB_DMA_OFFSET, dma_write, dma_write_pair,
    link_device::{Connection, Peer, Terms},
    report, usb_link as ul,
};
use super::{
    ActiveSlot, BULK_IN, BULK_OUT, CONFIGURE_ENDPOINT, DATA, EP0_TRANSACTION_ERROR, Endpoint0,
    Function, INPUT, IOC, ISP, NORMAL, RESET_ENDPOINT, SET_CONFIGURATION, SHORT_PACKET, STALL,
    STOP_ENDPOINT, hid, storage::dma_pointer,
};
use crate::descriptor::{CONFIG_HEADER_SIZE, MAX_CONFIG_SIZE, configuration_length};
use crate::ecm::get_configuration;
use crate::forward::{
    BUFFER, Buffer, Fault, Forward, Hardware, LARGE_BUFFER, LARGE_BUFFERS, MAX_PIPES, Pipe, Pipes,
    Place, pipes, place,
};
use crate::layout::Cursor;
use core::sync::atomic::Ordering;
use libtoren::dma::fence;
use libtoren::{Endpoint, Handle, Notification, clock_get};

/// TRBs per ring, the last one the Link TRB. One transfer at a time is on it.
const RING_ENTRIES: u64 = 16;
const RING_SLOTS: u64 = RING_ENTRIES - 1;
const RING_BYTES: u64 = RING_ENTRIES * TRB_SIZE;
/// The buffers after the ring page. None crosses a 64 KiB boundary: a small one is a page, and a large one begins at such
/// a boundary, because the allocation is aligned to its size.
const BUFFERS: u64 = PAGE;
const LARGE: u64 = LARGE_BUFFER as u64;
const _: () = assert!(LARGE == 1 << 16 && BUFFERS + MAX_PIPES as u64 * PAGE <= LARGE);
const _: () = assert!(BUFFER as u64 == PAGE && MAX_PIPES as u64 * RING_BYTES <= PAGE);
/// One DMA allocation is a power of two (docs/ABI.md, 29).
pub(in crate::target) const DMA_PAGES: u32 =
    ((1 + LARGE_BUFFERS as u32) * (LARGE / PAGE) as u32).next_power_of_two();
/// Transfers that can end while a command or a control transfer is waited for, each with the event of its stop.
pub(in crate::target) const TRANSFERS: usize = 2 * MAX_PIPES;
/// Configurations looked through for the one the guest wants.
const MAX_CONFIGURATIONS: u8 = 8;
/// Transfer events of a stopped endpoint (xHCI 1.2, 6.4.5): 26 to 28.
const STOPPED: core::ops::RangeInclusive<u32> = 26..=28;

/// Our object of the link, and the monitor's.
const MINE_VA: u64 = 0x3600_0000;
const THEIRS_VA: u64 = 0x3c00_0000;
const STATE_VA: u64 = 0x3680_0000;
/// `mem_map`: writable (docs/ABI.md).
const MAP_WRITE: u64 = 1;
const TERMS: Terms = Terms {
    protocol: ul::PROTOCOL,
    version: ul::VERSION,
    attach: ul::ATTACH,
    pages: ul::PAGES,
    busy: ul::ERR_BUSY,
};
const _: () = assert!(ul::OK == 0 && ul::FAILURE == u32::MAX);

/// The pause after a failed attempt to connect, doubled each time up to the second number.
const RETRY_NS: u64 = 1_000_000_000;
const RETRY_MAX_NS: u64 = 16_000_000_000;
/// Bytes carried at once, and for how long before the keyboard gets its turn.
const CHUNK: usize = 512;
const TURN_NS: u64 = 2_000_000;
/// How often the driver looks whether the monitor still runs. It can end without a word.
const LOOK_NS: u64 = 2_000_000_000;

/// The controller's side of the device's pipes.
struct Controller {
    pipes: Pipes,
    rings: [Cursor; MAX_PIPES],
    /// The transfer on each ring, by its device address and length.
    pending: [Option<(u64, usize)>; MAX_PIPES],
    /// Those that have ended, until [`carry`] tells the guest.
    ended: [Option<Result<usize, Fault>>; MAX_PIPES],
}

impl Controller {
    const fn new() -> Self {
        Self {
            pipes: [None; MAX_PIPES],
            rings: [const { Cursor::new() }; MAX_PIPES],
            pending: [None; MAX_PIPES],
            ended: [None; MAX_PIPES],
        }
    }
}

fn dci(pipe: Pipe) -> u32 {
    u32::from(pipe.address & 15) * 2 + u32::from(pipe.address >> 7)
}

fn ring_offset(pipe: usize) -> u64 {
    pipe as u64 * RING_BYTES
}

/// Where a pipe's buffer is in the DMA range, and its size.
fn buffer(pipes: &Pipes, pipe: usize) -> (u64, usize) {
    let place = place(pipes, pipe);
    let offset = match place {
        Place::Small => BUFFERS + pipe as u64 * PAGE,
        Place::Large(index) => (1 + index as u64) * LARGE,
    };
    (offset, place.size())
}

/// The device while the guest uses it, with what it takes to reach it.
struct Reach<'a, 'b> {
    controller: &'a mut Controller,
    endpoint: &'a Endpoint0,
    /// Endpoint 0's ring.
    transfer: &'a mut Cursor,
    /// Of the device descriptor: the USB version, and the number of configurations.
    major: u8,
    configurations: u8,
    io: &'a EventRegisters<'b>,
    rings: &'a mut Rings,
    ports: &'a mut RootPorts,
    /// The device can no longer be used.
    failed: Option<&'static str>,
}

impl Reach<'_, '_> {
    fn command(&mut self, kind: u32, parameter: u64, dci: u32) -> Result<(), &'static str> {
        let slot = self.endpoint.slot;
        let answer = self.rings.issue(
            self.io,
            self.ports,
            self.endpoint.doorbell,
            parameter,
            (kind << 10) | (dci << 16) | (slot << 24),
            None,
        )?;
        if answer != slot {
            return Err("command completion for wrong slot");
        }
        Ok(())
    }

    /// Ends what runs on a pipe. Its context stays, stopped.
    fn stop(&mut self, pipe: usize) -> Result<(), &'static str> {
        let Some(info) = self.controller.pipes[pipe] else {
            return Ok(());
        };
        let dci = dci(info);
        if self.endpoint.endpoint_state(dci) == 1
            && let Err(error) = self.command(STOP_ENDPOINT, 0, dci)
            // It can halt just before.
            && self.endpoint.endpoint_state(dci) != 2
        {
            return Err(error);
        }
        if self.endpoint.endpoint_state(dci) == 2 {
            self.command(RESET_ENDPOINT, 0, dci)?;
        }
        self.controller.pending[pipe] = None;
        self.controller.ended[pipe] = None;
        // Its events came before the command's.
        self.rings
            .discard_endpoint_transfers(self.endpoint.slot, dci);
        Ok(())
    }

    /// Configure Endpoint: takes `drop` away and adds `add`, with new rings. The endpoints are stopped.
    fn change(&mut self, drop: &Pipes, add: &Pipes) -> Result<(), &'static str> {
        let mask = |pipes: &Pipes| {
            pipes
                .iter()
                .flatten()
                .fold(0, |mask, pipe| mask | (1 << dci(*pipe)))
        };
        let endpoint = self.endpoint;
        let input = endpoint.offset + INPUT;
        let slot_context = input + endpoint.context_size;
        for offset in (input..input + 33 * endpoint.context_size).step_by(4) {
            dma_write(offset, 0);
        }
        for (index, pipe) in add.iter().enumerate() {
            let Some(pipe) = pipe else { continue };
            let ring = USB_DMA_OFFSET + ring_offset(index);
            for offset in (ring..ring + RING_BYTES).step_by(4) {
                dma_write(offset, 0);
            }
            self.controller.rings[index] = Cursor::new();
            let ring = endpoint.usb_dma + ring_offset(index);
            let context = slot_context + u64::from(dci(*pipe)) * endpoint.context_size;
            let words = match pipe.interval {
                Some(interval) => hid::context(interval, pipe.packet, ring),
                None => {
                    let kind = if pipe.address & 0x80 != 0 {
                        BULK_IN
                    } else {
                        BULK_OUT
                    };
                    [
                        0,
                        (u32::from(pipe.packet) << 16)
                            | (u32::from(pipe.burst) << 8)
                            | (kind << 3)
                            | (3 << 1),
                        ring as u32 | 1,
                        (ring >> 32) as u32,
                        3072, // Average TRB length (xHCI 4.14.1.1: 3 KiB for bulk).
                    ]
                }
            };
            for (word, value) in words.into_iter().enumerate() {
                dma_write(context + word as u64 * 4, value);
            }
        }
        dma_write(input, mask(drop));
        dma_write(input + 4, 1 | mask(add));
        // Those that stay count too.
        let kept = mask(&self.controller.pipes) & !mask(drop);
        endpoint.write_slot_context(slot_context, (1 | kept | mask(add) | 2).ilog2(), None);
        self.command(CONFIGURE_ENDPOINT, endpoint.dma + INPUT, 0)
    }

    fn try_restart(&mut self, pipe: usize) -> Result<(), &'static str> {
        self.stop(pipe)?;
        let mut only: Pipes = [None; MAX_PIPES];
        only[pipe] = self.controller.pipes[pipe];
        self.change(&only, &only)
    }

    /// A request on endpoint 0. The data stays in its buffer.
    #[inline(never)]
    fn ask(&mut self, setup: u64, length: usize) -> Result<usize, Fault> {
        let mut data = [0; MAX_CONFIG_SIZE];
        // Data to the device goes through `ask_into`.
        debug_assert!(length == 0 || setup & 0x80 != 0);
        self.ask_into(setup, &mut data[..length])
    }

    fn ask_into(&mut self, setup: u64, data: &mut [u8]) -> Result<usize, Fault> {
        if self.failed.is_some() {
            return Err(Fault::Other);
        }
        match self
            .endpoint
            .control(self.io, self.rings, self.ports, self.transfer, setup, data)
        {
            Ok(Some(length)) => Ok(length),
            Ok(None) => Err(Fault::Stall),
            Err(EP0_TRANSACTION_ERROR) => Err(Fault::Other),
            Err(error) => Err(self.fail(error)),
        }
    }

    /// The pipes of the configuration with this number.
    #[inline(never)]
    fn find(&mut self, value: u8) -> Result<Pipes, Fault> {
        let mut bytes = [0; MAX_CONFIG_SIZE];
        for index in 0..self.configurations.min(MAX_CONFIGURATIONS) {
            let request = get_configuration(index);
            let header = &mut bytes[..CONFIG_HEADER_SIZE];
            if self.ask_into(request, header)? != CONFIG_HEADER_SIZE || header[5] != value {
                continue;
            }
            let total = configuration_length(&bytes).ok_or(Fault::Stall)?;
            let whole = &mut bytes[..total];
            if self.ask_into(request, whole)? != total {
                return Err(Fault::Stall);
            }
            return pipes(whole, self.major, self.endpoint.speed).ok_or(Fault::Stall);
        }
        Err(Fault::Stall)
    }

    fn try_configure(&mut self, pipes: &Pipes) -> Result<(), &'static str> {
        for pipe in 0..MAX_PIPES {
            self.stop(pipe)?;
        }
        let before = core::mem::replace(&mut self.controller.pipes, [None; MAX_PIPES]);
        self.change(&before, pipes)?;
        self.controller.pipes = *pipes;
        Ok(())
    }

    fn fail(&mut self, error: &'static str) -> Fault {
        self.failed.get_or_insert(error);
        Fault::Other
    }
}

impl Hardware for Reach<'_, '_> {
    fn start(&mut self, pipe: usize, length: usize) {
        let Some(info) = self.controller.pipes[pipe] else {
            return;
        };
        let dci = dci(info);
        // After a fault. The guest has cleared a stall by now, or the device stalls again.
        if self.failed.is_none()
            && self.endpoint.endpoint_state(dci) == 2
            && let Err(error) = self.try_restart(pipe)
        {
            self.fail(error);
        }
        let (buffer, size) = buffer(&self.controller.pipes, pipe);
        if self.failed.is_some() || length > size {
            return;
        }
        let cursor = &mut self.controller.rings[pipe];
        let ring = ring_offset(pipe);
        let offset = ring + cursor.index * TRB_SIZE;
        let trb = USB_DMA_OFFSET + offset;
        dma_write_pair(trb, self.endpoint.usb_dma + buffer);
        dma_write(trb + 8, length as u32);
        if cursor.index + 1 == RING_SLOTS {
            let link = USB_DMA_OFFSET + ring + RING_SLOTS * TRB_SIZE;
            dma_write_pair(link, self.endpoint.usb_dma + ring);
            dma_write(link + 8, 0);
            dma_write(link + 12, (LINK << 10) | TOGGLE_CYCLE | cursor.cycle);
        }
        fence(Ordering::Release);
        dma_write(trb + 12, (NORMAL << 10) | IOC | ISP | cursor.cycle);
        cursor.advance(RING_SLOTS);
        self.controller.pending[pipe] = Some((self.endpoint.usb_dma + offset, length));
        self.endpoint.ring_doorbell(self.io, dci);
    }

    fn control(&mut self, setup: [u8; 8], data: &mut [u8]) -> Result<usize, Fault> {
        let [kind, request, v0, v1, i0, i1, l0, l1] = setup;
        let length = usize::from(u16::from_le_bytes([l0, l1])).min(MAX_CONFIG_SIZE);
        let setup = u64::from_le_bytes([kind, request, v0, v1, i0, i1, 0, 0]);
        if !data.is_empty() && kind & 0x80 == 0 {
            return self.ask_into(setup, data);
        }
        // What `Endpoint0::control` cannot do.
        if (kind & 0x80 != 0) != (length != 0) {
            return Err(Fault::Stall);
        }
        self.ask(setup, length)
    }

    fn configure(&mut self, value: u8) -> Result<Pipes, Fault> {
        let pipes = match value {
            0 => [None; MAX_PIPES],
            _ => self.find(value)?,
        };
        self.try_configure(&pipes)
            .map_err(|error| self.fail(error))?;
        self.ask(SET_CONFIGURATION | (u64::from(value) << 16), 0)?;
        report(format_args!(
            "xhci-driver: {} configuration {value} for the driver VM, {} pipes\n",
            self.endpoint.location,
            pipes.iter().flatten().count(),
        ));
        Ok(pipes)
    }

    fn restart(&mut self, pipe: usize) {
        if self.failed.is_none()
            && let Err(error) = self.try_restart(pipe)
        {
            self.fail(error);
        }
    }

    fn write(&mut self, pipe: usize, offset: usize, data: &[u8]) {
        assert!(pipe < MAX_PIPES && offset + data.len() <= BUFFER);
        let (start, _) = buffer(&self.controller.pipes, pipe);
        // SAFETY: inside the pipe's buffer in the mapped DMA range. `Forward` writes only while no transfer uses it.
        unsafe {
            dma_pointer(USB_DMA_OFFSET + start + offset as u64)
                .copy_from_nonoverlapping(data.as_ptr(), data.len());
        }
    }

    fn read(&mut self, buffer: Buffer, offset: usize, data: &mut [u8]) {
        let (start, size) = match buffer {
            Buffer::Control => (self.endpoint.offset + DATA, MAX_CONFIG_SIZE),
            Buffer::Pipe(pipe) => {
                assert!(pipe < MAX_PIPES);
                let (start, size) = self::buffer(&self.controller.pipes, pipe);
                (USB_DMA_OFFSET + start, size)
            }
        };
        assert!(offset + data.len() <= size);
        fence(Ordering::Acquire);
        // SAFETY: inside a buffer in the mapped DMA range, whose transfer has ended.
        unsafe {
            dma_pointer(start + offset as u64)
                .cast_const()
                .copy_to_nonoverlapping(data.as_mut_ptr(), data.len());
        }
    }
}

/// The connection to the driver VM's monitor, and the device it has.
pub(in crate::target) struct Guest {
    peer: Peer,
    link: Option<(ul::Stream, Connection)>,
    /// The device's slot; a device in the same slot later is another one.
    slot: Option<u32>,
    /// The monitor has not heard yet that its device is gone.
    owes_detach: bool,
    retry: u64,
    pause: u64,
    /// The next time to look whether the monitor runs.
    look: u64,
    forward: Forward,
    controller: Controller,
}

impl Guest {
    /// `wake` is this driver's one notification. Call it once. The result is too large for the 16 KiB stack.
    #[inline(never)]
    pub(in crate::target) fn new(
        service: Handle,
        wake: Notification,
    ) -> Result<&'static mut Self, &'static str> {
        const PAGES: u64 = (size_of::<Guest>() as u64).div_ceil(PAGE);
        let at = libtoren::window(STATE_VA);
        // SAFETY: nothing else in this program uses this range, which this program can write from now on. A second
        // call fails.
        unsafe { libtoren::mem_map(at, PAGES * PAGE, MAP_WRITE) }
            .map_err(|_| "no memory for the driver VM's device")?;
        let guest = at as *mut Self;
        // SAFETY: the range is mapped for good, aligned to a page, large enough, and only used through this reference.
        Ok(unsafe {
            guest.write(Self::empty(service, wake));
            &mut *guest
        })
    }

    fn empty(service: Handle, wake: Notification) -> Self {
        Self {
            peer: Peer {
                service: Endpoint(service),
                wake,
                windows: [MINE_VA, THEIRS_VA],
                terms: TERMS,
            },
            link: None,
            slot: None,
            owes_detach: false,
            retry: 0,
            pause: 0,
            look: 0,
            forward: Forward::new(),
            controller: Controller::new(),
        }
    }

    /// Connects the device when it comes, takes it away when it goes, and carries what waits. Lowers `end` to the
    /// time it wants to be called again.
    #[inline(never)]
    pub(in crate::target) fn service(
        &mut self,
        io: &EventRegisters<'_>,
        rings: &mut Rings,
        ports: &mut RootPorts,
        slots: &mut super::Slots,
        now: u64,
        end: &mut u64,
    ) {
        let device = slots.iter_mut().flatten().find(|slot| {
            !slot.retiring_requested && matches!(slot.function, Function::Guest { .. })
        });
        let slot = device.as_ref().map(|device| device.endpoint.slot);
        if slot != self.slot {
            self.disconnect();
            self.slot = slot;
            (self.retry, self.pause) = (0, 0);
            self.controller = Controller::new();
        }
        let mut start_over = false;
        if let Some((_, connection)) = &self.link {
            if now >= self.look {
                self.look = now.saturating_add(LOOK_NS);
                if !Notification(connection.bell.handle()).is_heard() {
                    report(format_args!(
                        "xhci-driver: the driver VM has ended, waiting for the next\n"
                    ));
                    self.disconnect();
                    // The next one never had the device.
                    self.owes_detach = false;
                    start_over = true;
                }
            }
            *end = (*end).min(self.look);
        }
        if start_over {
            if let Some(device) = device {
                let location = device.location();
                device.queue_retirement();
                begin_anew(io, ports, slots, location, now);
            }
            *end = now;
            return;
        }
        if self.link.is_none() && (self.owes_detach || device.is_some()) {
            if now < self.retry {
                *end = (*end).min(self.retry);
                return;
            }
            if let Err(error) = self.connect(device.as_deref()) {
                // One line, not one per try.
                if self.pause == 0 {
                    report(format_args!(
                        "xhci-driver: the driver VM does not answer yet: {error:?}\n"
                    ));
                }
                self.pause = (self.pause * 2).clamp(RETRY_NS, RETRY_MAX_NS);
                self.retry = now.saturating_add(self.pause);
                *end = (*end).min(self.retry);
                return;
            }
        }
        let (Some((stream, connection)), Some(device)) = (&mut self.link, device) else {
            return;
        };
        // The controller takes one command at a time. Its end wakes the caller.
        if !rings.runtime_command_ready() {
            return;
        }
        let Function::Guest {
            major,
            configurations,
        } = device.function
        else {
            return;
        };
        let mut reach = Reach {
            controller: &mut self.controller,
            endpoint: &device.endpoint,
            transfer: &mut device.transfer,
            major,
            configurations,
            io,
            rings,
            ports,
            failed: None,
        };
        let carried = carry(&mut self.forward, stream, &mut reach);
        let failed = reach.failed;
        let told = !stream.take_signal()
            || Notification(connection.bell.handle())
                .signal(ul::SIGNAL)
                .is_ok();
        if let Some(error) = failed {
            report(format_args!(
                "xhci-driver: {} taken from the driver VM: {error}\n",
                device.endpoint.location
            ));
            device.queue_retirement();
            *end = now;
        }
        match carried {
            Ok(false) if told => {}
            Ok(true) if told => *end = now,
            _ => {
                report(format_args!(
                    "xhci-driver: the driver VM broke the protocol, connecting again\n"
                ));
                let location = device.location();
                device.queue_retirement();
                self.disconnect();
                begin_anew(io, ports, slots, location, now);
                *end = now;
            }
        }
    }

    /// Tells the monitor that its last device is gone if it has not heard, then offers this one.
    fn connect(&mut self, device: Option<&ActiveSlot>) -> Result<(), libtoren::Error> {
        if self.owes_detach {
            self.peer.call(ul::DETACH, &[], None)?;
            self.owes_detach = false;
        }
        let Some(device) = device else {
            return Ok(());
        };
        // `enum usb_device_speed` of Linux: 1 low, 2 full, 3 high, 5 USB 3, which is enough for its faster kinds. The
        // controller has low and full the other way round, and USB 3 from 4.
        let speed: u32 = match device.endpoint.speed {
            1 => 2,
            2 => 1,
            3 => 3,
            _ => 5,
        };
        let mut request = [0; ul::ATTACH_BYTES];
        request[..4].copy_from_slice(&speed.to_le_bytes());
        request[4..].copy_from_slice(&device.endpoint.slot.to_le_bytes());
        match self.peer.attach(&request) {
            Ok(connection) => {
                // SAFETY: both objects are mapped, `BYTES` long, and unmapped only after the stream is gone.
                let stream = unsafe { ul::Stream::new(connection.mine, connection.theirs) };
                self.link = Some((stream, connection));
                self.pause = 0;
                // The pipes keep what they had until the guest chooses a configuration, which ends it.
                self.forward = Forward::new();
                report(format_args!(
                    "xhci-driver: {} handed to the driver VM\n",
                    device.endpoint.location
                ));
                Ok(())
            }
            Err(error) => {
                // SAFETY: there is no stream.
                unsafe { self.peer.unmap() };
                // A call that took too long may still be answered.
                self.owes_detach = error == libtoren::Error::TimedOut;
                Err(error)
            }
        }
    }

    fn disconnect(&mut self) {
        if self.link.take().is_some() {
            // SAFETY: the stream is gone.
            unsafe { self.peer.unmap() };
            self.owes_detach = true;
        }
    }

    /// A transfer of the device ended. The next [`service`](Self::service) goes on with it.
    pub(in crate::target) fn complete(&mut self, event: &Event) {
        if STOPPED.contains(&event.code) || self.slot != Some(event.slot) {
            return;
        }
        for (pipe, pending) in self.controller.pending.iter_mut().enumerate() {
            let Some((address, length)) = *pending else {
                continue;
            };
            if address != event.pointer {
                continue;
            }
            *pending = None;
            self.controller.ended[pipe] = Some(match event.code {
                SUCCESS | SHORT_PACKET => Ok(length.saturating_sub(event.residual as usize)),
                STALL => Err(Fault::Stall),
                _ => Err(Fault::Other),
            });
        }
    }
}

/// The device goes to another guest, whose driver expects one that has just been plugged in, as Linux does after a computer has started.
/// This one still runs what the last guest loaded into it, in the middle of that guest's work (DOS-342). So it is reset, and
/// found again. The caller has given up its slot.
fn begin_anew(
    io: &EventRegisters<'_>,
    ports: &mut RootPorts,
    slots: &mut super::Slots,
    location: crate::hub::Location,
    now: u64,
) {
    report(format_args!(
        "xhci-driver: {location} is reset for the next driver VM\n"
    ));
    if location.depth == 0 {
        ports.start_over(io.regs, usize::from(location.root_port), now);
    } else {
        super::hub::start_over(slots, location, now);
    }
}

/// Moves what can be moved between the guest and the device. `true`: more waits, call again soon.
#[inline(never)]
fn carry(
    forward: &mut Forward,
    stream: &mut ul::Stream,
    reach: &mut Reach<'_, '_>,
) -> Result<bool, ()> {
    for pipe in 0..MAX_PIPES {
        if let Some(result) = reach.controller.ended[pipe].take() {
            forward.ended(pipe, result, reach);
        }
    }
    let mut bytes = [0; CHUNK];
    let end = clock_get().map_err(|_| ())?.saturating_add(TURN_NS);
    while clock_get().map_err(|_| ())? < end {
        let mut moved = false;
        let room = stream.room(CHUNK).map_err(|_| ())?.min(CHUNK);
        if room > 0 {
            let length = forward.emit(&mut bytes[..room], reach);
            stream.write(&bytes[..length]).map_err(|_| ())?;
            moved |= length > 0;
        }
        let waiting = stream.peek(&mut bytes).map_err(|_| ())?;
        let taken = forward.feed(&bytes[..waiting], reach).map_err(|_| ())?;
        stream.take(taken);
        moved |= taken > 0;
        if !moved {
            return Ok(false);
        }
    }
    Ok(true)
}

impl ActiveSlot {
    pub(in crate::target) fn is_guest(&self) -> bool {
        matches!(self.function, Function::Guest { .. })
    }
}
