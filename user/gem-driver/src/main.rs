// SPDX-License-Identifier: MIT OR Apache-2.0
//! User-space driver for Cadence's gigabit Ethernet controller (GEM), which is the network port of
//! the Raspberry Pi 5 (docs/NETWORK.md).
//!
//! The kernel grants one `pci-device` capability after it has stopped the controller, and the right
//! to offer `net-service` a link. The driver moves whole frames between the controller's two rings and
//! the link (`net-link.rs`). It never looks into a frame.
//!
//! It offers the other end of the cable 1000 Mbit/s only: for 10 and 100, RP1's clock for the port
//! would have to change with the speed, and that clock is not in the registers a driver gets.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod layout;

#[cfg(target_os = "none")]
#[path = "../../link-device.rs"]
mod link_device;
#[cfg(target_os = "none")]
#[path = "../../net-device.rs"]
mod net_device;
#[cfg(target_os = "none")]
#[path = "../../net-link.rs"]
#[allow(dead_code)] // shared with net-service
mod net_link;

#[cfg(target_os = "none")]
mod target {
    use crate::layout::{self as l, phy};
    use crate::net_device::{Card, Link};
    use crate::net_link as nl;
    use core::fmt::{self, Write};
    use core::sync::atomic::Ordering;
    use libtoren::dma::fence;
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Handle, Notification, clock_get, debug_write, hwlog, yield_now};

    libtoren::entry!(run);

    const REGISTERS_VA: u64 = 0x3200_0000;
    const DMA_VA: u64 = 0x3400_0000;
    /// Our object of the link, and the service's.
    const LINK_VA: [u64; 2] = [0x3500_0000, 0x3800_0000];
    const IRQ_BIT: u64 = 1;
    const _: () = assert!(IRQ_BIT & nl::SIGNAL == 0);
    const _: () = assert!(nl::FRAME_MAX as u64 <= l::BUFFER_BYTES);

    const MANAGEMENT_NS: u64 = 10_000_000;
    const PHY_RESET_NS: u64 = 500_000_000;
    /// The pause between two looks at the cable, and the longest wait without an interrupt.
    const LOOK_NS: u64 = 500_000_000;
    /// The least time between two sleeps that an interrupt can end.
    const BUSY_NS: u64 = 50_000;

    fn report(args: fmt::Arguments<'_>) {
        struct Line {
            bytes: [u8; 192],
            len: usize,
        }
        impl Write for Line {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                let take = text.len().min(self.bytes.len() - self.len);
                self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
                self.len += take;
                Ok(())
            }
        }
        let mut line = Line {
            bytes: [0; 192],
            len: 0,
        };
        let _ = line.write_fmt(args);
        if let Ok(text) = core::str::from_utf8(&line.bytes[..line.len]) {
            let _ = debug_write(text);
        }
    }

    fn now() -> Result<u64, &'static str> {
        clock_get().map_err(|_| "clock")
    }

    fn wait_for(timeout_ns: u64, mut done: impl FnMut() -> bool) -> Result<bool, &'static str> {
        let deadline = now()? + timeout_ns;
        while !done() {
            if now()? >= deadline {
                return Ok(false);
            }
            let _ = yield_now();
        }
        Ok(true)
    }

    #[derive(Clone, Copy)]
    struct Registers(u64);

    impl Registers {
        fn at(self, offset: u64) -> *mut u32 {
            assert!(offset.is_multiple_of(4) && offset < l::PAGE);
            core::ptr::without_provenance_mut((self.0 + offset) as usize)
        }
        fn read(self, offset: u64) -> u32 {
            // SAFETY: an aligned register inside the first mapped page.
            unsafe { self.at(offset).read_volatile() }
        }
        fn write(self, offset: u64, value: u32) {
            // SAFETY: as in `read`.
            unsafe { self.at(offset).write_volatile(value) }
        }

        fn management(self, frame: u32) -> Result<u16, &'static str> {
            let idle = || self.read(l::STATUS) & l::MANAGEMENT_IDLE != 0;
            self.write(l::MANAGEMENT, frame);
            if !wait_for(MANAGEMENT_NS, idle)? {
                return Err("the management port stays busy");
            }
            Ok(self.read(l::MANAGEMENT) as u16)
        }
    }

    /// Shared with the controller: accessed only through raw pointers, but for a buffer that the
    /// controller has given back.
    fn dma_ptr<T>(offset: u64) -> *mut T {
        assert!(
            offset.is_multiple_of(core::mem::align_of::<T>() as u64)
                && offset + core::mem::size_of::<T>() as u64 <= l::DMA_PAGES * l::PAGE
        );
        core::ptr::without_provenance_mut::<T>((libtoren::window(DMA_VA) + offset) as usize)
    }

    fn dma_write(offset: u64, value: u32) {
        // SAFETY: inside the DMA memory (`dma_ptr`).
        unsafe { dma_ptr::<u32>(offset).write_volatile(value) }
    }

    fn dma_read(offset: u64) -> u32 {
        // SAFETY: inside the DMA memory (`dma_ptr`).
        unsafe { dma_ptr::<u32>(offset).read_volatile() }
    }

    /// The chip that drives the cable.
    #[derive(Clone, Copy)]
    struct Phy {
        registers: Registers,
        address: u32,
    }

    impl Phy {
        fn read(self, register: u32) -> Result<u16, &'static str> {
            self.registers
                .management(l::management(self.address, register, None))
        }

        fn write(self, register: u32, value: u16) -> Result<(), &'static str> {
            self.registers
                .management(l::management(self.address, register, Some(value)))
                .map(drop)
        }

        /// Find it, bring it into a known state and let it talk to the other end.
        fn start(registers: Registers) -> Result<Self, &'static str> {
            let mut found = None;
            for address in 0..32 {
                let phy = Phy { registers, address };
                let id = [phy.read(phy::IDENTITY)?, phy.read(phy::IDENTITY + 1)?];
                if !matches!(id, [0 | 0xffff, _]) {
                    found = Some((phy, id));
                    break;
                }
            }
            let (phy, id) = found.ok_or("no chip answers at the management port")?;
            phy.write(phy::CONTROL, phy::RESET)?;
            let mut gone = false;
            let reset = wait_for(PHY_RESET_NS, || match phy.read(phy::CONTROL) {
                Ok(control) => control & phy::RESET == 0,
                Err(_) => {
                    gone = true;
                    true
                }
            })?;
            if !reset || gone {
                return Err("the chip at the management port does not reset");
            }
            if id[0] == phy::BROADCOM {
                phy.write(phy::AUXILIARY, phy::AUXILIARY_READ_7)?;
                let value = phy.read(phy::AUXILIARY)?;
                phy.write(phy::AUXILIARY, phy::receive_delay(value))?;
                phy.write(phy::SHADOW, phy::SHADOW_READ_3)?;
                let value = phy.read(phy::SHADOW)?;
                phy.write(phy::SHADOW, phy::transmit_delay(value))?;
            }
            phy.write(phy::OFFER, phy::OFFER_NOTHING)?;
            phy.write(phy::OFFER_1000, phy::FULL_1000)?;
            phy.write(phy::CONTROL, phy::NEGOTIATE)?;
            report(format_args!(
                "gem: port chip {:04x}:{:04x} at {}\n",
                id[0], id[1], phy.address
            ));
            Ok(phy)
        }

        fn link(self) -> Result<phy::Link, &'static str> {
            // The link bit remembers a loss until it is read.
            self.read(phy::STATUS)?;
            Ok(phy::link(
                self.read(phy::STATUS)?,
                self.read(phy::ANSWER_1000)?,
            ))
        }
    }

    struct Port {
        registers: Registers,
        dma: u64,
        queues: u32,
        /// The next receive descriptor to look at.
        next: u64,
        /// The next transmit descriptor to fill, and how many before it are the controller's.
        fill: u64,
        in_flight: u64,
    }

    impl Port {
        /// Both rings from the beginning. Frames on the way are lost, as a network may.
        fn start(&mut self) {
            let r = self.registers;
            r.write(l::CONTROL, l::MANAGEMENT_ON);
            for n in 0..l::RECEIVE_BUFFERS {
                self.give_back(n);
            }
            for n in 0..l::TRANSMIT_BUFFERS {
                let at = l::TRANSMIT_DESCRIPTORS + n * l::DESCRIPTOR_BYTES;
                let buffer = self.dma + l::TRANSMIT_DATA + n * l::BUFFER_BYTES;
                dma_write(at, buffer as u32);
                dma_write(at + 8, (buffer >> 32) as u32);
                dma_write(at + 4, l::transmit_word(n, None));
            }
            // The other queues have no work, and no room for a frame.
            dma_write(l::NO_TRANSMIT + 4, l::SENT | l::TRANSMIT_LAST);
            dma_write(l::NO_RECEIVE, l::RECEIVED | l::RECEIVE_LAST);
            fence(Ordering::SeqCst);
            (self.next, self.fill, self.in_flight) = (0, 0, 0);

            let low = |offset| (self.dma + offset) as u32;
            r.write(l::RECEIVE_RING, low(l::RECEIVE_DESCRIPTORS));
            r.write(l::TRANSMIT_RING, low(l::TRANSMIT_DESCRIPTORS));
            for queue in (1..8).filter(|queue| self.queues & 1 << queue != 0) {
                r.write(l::TRANSMIT_RINGS + 4 * (queue - 1), low(l::NO_TRANSMIT));
                r.write(l::RECEIVE_RINGS + 4 * (queue - 1), low(l::NO_RECEIVE));
            }
            r.write(l::RECEIVE_RING_HIGH, (self.dma >> 32) as u32);
            r.write(l::TRANSMIT_RING_HIGH, (self.dma >> 32) as u32);
            r.write(l::TRANSMIT_STATUS, u32::MAX);
            r.write(l::RECEIVE_STATUS, u32::MAX);
            r.write(
                l::CONTROL,
                l::MANAGEMENT_ON | l::RECEIVE_ON | l::TRANSMIT_ON,
            );
        }

        /// Receive buffer `n` is free for a frame.
        fn give_back(&self, n: u64) {
            let at = l::RECEIVE_DESCRIPTORS + n * l::DESCRIPTOR_BYTES;
            let buffer = self.dma + l::RECEIVE_DATA + n * l::BUFFER_BYTES;
            dma_write(at + 4, 0);
            dma_write(at + 8, (buffer >> 32) as u32);
            fence(Ordering::Release);
            dma_write(at, l::receive_word(n, buffer));
        }

        /// Pass on the frames that have arrived, or drop them when there is no link or it is full,
        /// as a network may.
        fn receive(&mut self, link: &mut Link) {
            // One turn of the ring at most, so that sending gets its turn too.
            for _ in 0..l::RECEIVE_BUFFERS {
                let at = l::RECEIVE_DESCRIPTORS + self.next * l::DESCRIPTOR_BYTES;
                if dma_read(at) & l::RECEIVED == 0 {
                    return;
                }
                fence(Ordering::Acquire);
                let length = l::received(dma_read(at + 4)).unwrap_or(0);
                if (nl::HEADER..=nl::FRAME_MAX).contains(&length)
                    && let Some(ring) = link.ring()
                {
                    let buffer = l::RECEIVE_DATA + self.next * l::BUFFER_BYTES;
                    // SAFETY: the buffer lies in the DMA memory and is longer than `FRAME_MAX`.
                    // The controller gave it back, and gets it again only below, after this
                    // slice is gone.
                    let frame =
                        unsafe { core::slice::from_raw_parts(dma_ptr::<u8>(buffer), length) };
                    if ring.send(frame).is_err() {
                        link.break_off();
                    }
                }
                self.give_back(self.next);
                self.next = (self.next + 1) % l::RECEIVE_BUFFERS;
            }
        }

        /// Has the controller given back a buffer?
        fn work(&self) -> bool {
            let received = l::RECEIVE_DESCRIPTORS + self.next * l::DESCRIPTOR_BYTES;
            dma_read(received) & l::RECEIVED != 0 || self.in_flight > 0 && self.sent()
        }

        /// Is the oldest frame of those in flight sent?
        fn sent(&self) -> bool {
            let n = (self.fill + l::TRANSMIT_BUFFERS - self.in_flight) % l::TRANSMIT_BUFFERS;
            dma_read(l::TRANSMIT_DESCRIPTORS + n * l::DESCRIPTOR_BYTES + 4) & l::SENT != 0
        }

        /// The buffers of sent frames are free again.
        fn reclaim(&mut self) {
            while self.in_flight > 0 && self.sent() {
                self.in_flight -= 1;
            }
        }

        /// Send what waits in the link, as long as buffers are free.
        fn transmit(&mut self, ring: &mut nl::Ring) -> Result<(), nl::Broken> {
            let mut result = Ok(());
            // One stays the driver's, where the controller stops.
            while self.in_flight < l::TRANSMIT_BUFFERS - 1 {
                let buffer = l::TRANSMIT_DATA + self.fill * l::BUFFER_BYTES;
                // SAFETY: the buffer lies in the DMA memory and is that long. It is not in flight.
                let frame = unsafe { &mut *dma_ptr::<[u8; nl::FRAME_MAX]>(buffer) };
                let length = match ring.receive(frame) {
                    Ok(Some(length)) => length,
                    Ok(None) => break,
                    Err(broken) => {
                        result = Err(broken);
                        break;
                    }
                };
                // The frame before the word that hands it over.
                fence(Ordering::Release);
                dma_write(
                    l::TRANSMIT_DESCRIPTORS + self.fill * l::DESCRIPTOR_BYTES + 4,
                    l::transmit_word(self.fill, Some(length)),
                );
                self.fill = (self.fill + 1) % l::TRANSMIT_BUFFERS;
                self.in_flight += 1;
            }
            self.push();
            result
        }

        /// The controller stops at the first descriptor without a frame, also when one is filled
        /// at that moment. So look at every turn whether it has to be started.
        fn push(&self) {
            let r = self.registers;
            fence(Ordering::SeqCst);
            if self.in_flight > 0 && r.read(l::TRANSMIT_STATUS) & l::TRANSMIT_GOING == 0 {
                r.write(
                    l::CONTROL,
                    l::MANAGEMENT_ON | l::RECEIVE_ON | l::TRANSMIT_ON | l::TRANSMIT_START,
                );
            }
        }

        /// Clear the interrupt before looking at the rings: what comes after raises it again.
        fn acknowledge(&mut self) -> Result<(), &'static str> {
            let r = self.registers;
            let mut seen = 0;
            // The interrupt is told on its rise only, so it has to fall.
            for _ in 0..8 {
                let interrupts = r.read(l::INTERRUPTS);
                if interrupts == u32::MAX {
                    return Err("the controller does not answer any more");
                }
                if interrupts & l::WANTED == 0 {
                    break;
                }
                seen |= interrupts;
                r.write(l::INTERRUPTS, interrupts);
            }
            if seen & l::MEMORY_FAILED != 0 {
                return Err("the controller cannot reach its memory");
            }
            r.write(l::RECEIVE_STATUS, r.read(l::RECEIVE_STATUS));
            let status = r.read(l::TRANSMIT_STATUS);
            if status & l::TRANSMIT_ERRORS != 0 {
                hwlog!("transmit failed, status {status:#x}: starting the rings again");
                self.start();
            }
            Ok(())
        }
    }

    #[inline(never)]
    fn run(start: Startup<'_>) -> u32 {
        hwlog::refresh(0);
        let result = match (start.capability("pci-device"), start.capability("net-link")) {
            (Some(device), Some(service)) => drive(device, service),
            _ => Err("missing capability"),
        };
        if let Err(error) = result {
            report(format_args!("gem: result: FAIL {error}\n"));
        }
        1
    }

    fn drive(device: Handle, service: Handle) -> Result<(), &'static str> {
        // SAFETY: this process reserves the window for the registers.
        unsafe {
            libtoren::pci_map_mmio(
                device,
                0,
                0,
                libtoren::window(REGISTERS_VA),
                l::REGISTER_PAGES * l::PAGE,
            )
        }
        .map_err(|_| "register mapping denied (the kernel's PCI: line says why)")?;
        let r = Registers(libtoren::window(REGISTERS_VA));
        let revision = r.read(l::REVISION);
        let built = r.read(l::BUILT_6);
        if revision == u32::MAX {
            return Err("the controller does not answer");
        }
        if built & l::BUILT_64_BIT == 0 {
            return Err("the controller has no 64-bit addresses");
        }
        let mac = l::mac(l::ADDRESS.map(|at| r.read(at))).ok_or("the port has no address")?;
        // Bus mastering is off while DMA is allocated.
        // SAFETY: this range is reserved for DMA and published only below.
        let dma = unsafe {
            libtoren::pci_dma_alloc_map(device, libtoren::window(DMA_VA), l::DMA_PAGES * l::PAGE)
        }
        .map_err(|_| "DMA allocation")?;
        let notify = Notification::create().map_err(|_| "notification")?;
        let wake = Notification(notify.handle());
        libtoren::pci_irq_bind(device, wake, IRQ_BIT).map_err(|_| "interrupt")?;
        libtoren::pci_enable_bus_master(device).map_err(|_| "bus master denied")?;

        r.write(l::CONTROL, l::CLEAR_COUNTERS);
        // The controller takes frames for this address from the write of the second half on.
        for at in l::ADDRESS {
            r.write(at, r.read(at));
        }
        r.write(l::CONFIG, l::config(r.read(l::BUILT_1)));
        r.write(l::USER, l::USER_RGMII);
        r.write(l::DMA_CONFIG, l::DMA_CONFIG_VALUE);
        r.write(l::PIPELINE, l::PIPELINE_VALUE);
        // The controller has no reset of its own: what another system may have turned on goes off here.
        for at in l::EARLY {
            r.write(at, 0u32);
        }
        r.write(l::CONTROL, l::MANAGEMENT_ON);
        report(format_args!(
            "gem: controller {revision:#010x}, queues {:#x}\n",
            built & 0xff
        ));
        let phy = Phy::start(r)?;
        let mut port = Port {
            registers: r,
            dma,
            queues: l::queues(built),
            next: 0,
            fill: 0,
            in_flight: 0,
        };
        port.start();
        r.write(l::INTERRUPTS, u32::MAX);

        let mut link = Link::new("gem-driver", service, wake, LINK_VA);
        let mut state = phy::Link::Down;
        let mut look = 0;
        let mut slept = 0;
        loop {
            let time = now()?;
            hwlog::refresh(time);
            if time >= look {
                look = time + LOOK_NS;
                let found = phy.link()?;
                if found != state {
                    state = found;
                    report(format_args!(
                        "gem: {}\n",
                        match found {
                            phy::Link::Up => "connected, 1000 Mbit/s",
                            phy::Link::Down => "no cable",
                            phy::Link::Slower =>
                                "the other end has no 1000 Mbit/s, which this driver needs",
                        }
                    ));
                }
            }
            r.write(l::INTERRUPTS_OFF, l::WANTED);
            port.acknowledge()?;
            port.receive(&mut link);
            port.reclaim();
            let card = Card {
                number: 1,
                mac,
                mtu: nl::MTU_MAX as u16,
                carrier: state == phy::Link::Up,
            };
            let mut end = look;
            link.service(Some(card), time, &mut end, report, |ring| {
                port.transmit(ring)
            });
            // Not more than 200 interrupts in one of the kernel's ticks of 10 ms: it takes a
            // device with more than 256 for a broken one. Under that load, look again instead.
            if now()?.saturating_sub(slept) < BUSY_NS {
                let _ = yield_now();
                continue;
            }
            // A frame that came while the interrupts were off raises none afterwards.
            r.write(l::INTERRUPTS_ON, l::WANTED);
            if port.work() {
                continue;
            }
            slept = now()?;
            match wake.wait(Deadline::At(end)) {
                Ok(_) | Err(libtoren::Error::TimedOut) => {}
                Err(_) => return Err("interrupt wait failed"),
            }
        }
    }
}
