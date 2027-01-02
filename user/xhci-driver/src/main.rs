// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod adapters;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod choose;
#[cfg(any(test, target_os = "none"))]
mod descriptor;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod ecm;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod forward;
#[cfg(any(test, target_os = "none"))]
mod hid;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod hub;
#[cfg(any(test, target_os = "none"))]
mod keys;
#[cfg(any(test, target_os = "none"))]
mod layout;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod mailbox;
#[cfg(any(test, target_os = "none"))]
mod pointer;
#[cfg(any(test, target_os = "none"))]
mod ports;
#[cfg(any(test, target_os = "none"))]
mod report;

#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod bot;

#[cfg(target_os = "none")]
#[path = "../../disk-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod disk_protocol;

#[cfg(target_os = "none")]
#[path = "../../net-link.rs"]
#[allow(dead_code)] // shared with net-service
mod net_link;

#[cfg(target_os = "none")]
#[path = "../../link-device.rs"]
mod link_device;
#[cfg(target_os = "none")]
#[path = "../../net-device.rs"]
mod net_device;

#[cfg(target_os = "none")]
#[path = "../../usb-link.rs"]
#[allow(dead_code)] // shared with vm-host
mod usb_link;

#[cfg(target_os = "none")]
#[path = "../../disk-serve.rs"]
mod serve;

#[cfg(target_os = "none")]
mod target {
    mod endpoint0;
    use crate::keys::{Backlog, Keyboard};
    use crate::layout::{
        COMMAND_ENTRIES, Cursor, EVENT_ENTRIES, dma_room, scratchpad_chunk, scratchpad_count,
        slots_beside,
    };
    use crate::pointer::Pointer;
    use crate::ports::{
        Action, CONNECTED, MAX_PORTS, PORT_POWER, PORT_POWER_CONTROL, PortState, Protocol, Turns,
        disable_write, drain_status, power_write, protocols,
    };
    use crate::{link_device, net_device, net_link, usb_link};
    use core::fmt::{self, Write};
    use core::sync::atomic::Ordering;
    use endpoint0::Endpoint0;
    use endpoint0::{disk, forward, hub, net, storage};
    use libtoren::dma::fence;
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Handle, Notification, clock_get, debug_write, hwlog, yield_now};

    libtoren::entry!(run);

    const PAGE: u64 = 4096;
    const BAR_VA: u64 = 0x3200_0000;
    const DMA_VA: u64 = 0x3300_0000;
    /// How much of BAR0 has a place in this process: 1 MiB. Only the pages with registers that the
    /// driver uses are mapped. Controllers in graphics cards have theirs past 64 KiB (DOS-187).
    const MMIO_PAGES: u64 = 256;
    const DCBAA: u64 = 0;
    const COMMAND_RING: u64 = 512;
    const ERST: u64 = 1024;
    const EVENT_RING: u64 = 2048;
    const SCRATCHPAD_ARRAY: u64 = PAGE;
    const SCRATCHPAD_PAGES: u64 = 2 * PAGE;
    /// USB disks (`endpoint0/storage.rs`): a page of bulk rings, CBW and CSW for each, and the
    /// 64 KiB data range, above the slots' DMA.
    const STORAGE_DMA_OFFSET: u64 = 0x80_0000;
    const STORAGE_DATA_OFFSET: u64 = 0x81_0000;
    /// The network adapter's rings and frames (`endpoint0/net.rs`), above the storage range.
    const NET_DMA_OFFSET: u64 = 0x83_0000;
    const STORAGE_PAGES: u32 = storage::MAX_DISKS + (storage::DATA_BYTES / PAGE) as u32;
    const _: () = assert!(
        STORAGE_DMA_OFFSET + storage::MAX_DISKS as u64 * PAGE <= STORAGE_DATA_OFFSET
            && STORAGE_DATA_OFFSET + storage::DATA_BYTES <= NET_DMA_OFFSET
    );
    /// The driver VM's device (`endpoint0/forward.rs`).
    const USB_DMA_OFFSET: u64 = 0x84_0000;
    const _: () = assert!(NET_DMA_OFFSET + net::DMA_PAGES as u64 * PAGE <= USB_DMA_OFFSET);
    // One entry for the scratchpads and one for each slot.
    const _: () = assert!(DCBAA + 8 * (endpoint0::MAX_SLOTS as u64 + 1) <= COMMAND_RING);
    const _: () = assert!(COMMAND_RING + COMMAND_ENTRIES * TRB_SIZE <= ERST);
    const _: () = assert!(EVENT_RING + EVENT_ENTRIES * TRB_SIZE <= PAGE);
    const _: () = assert!(
        endpoint0::DMA_OFFSET + endpoint0::DMA_PAGES as u64 * PAGE * endpoint0::MAX_SLOTS as u64
            <= STORAGE_DMA_OFFSET
    );
    const TRB_SIZE: u64 = 16;
    const COMMAND_SLOTS: u64 = COMMAND_ENTRIES - 1;
    const COMMAND_RING_ALTERNATE: u64 = 1088;
    const ABORT_TIMEOUT_NS: u64 = 5_000_000_000;
    const CRCR_ABORT: u32 = 1 << 2;
    const CRCR_RUNNING: u32 = 1 << 3;
    const COMMAND_RING_STOPPED: u32 = 24;
    const COMMAND_ABORTED: u32 = 25;
    const _: () = assert!(COMMAND_RING_ALTERNATE + COMMAND_ENTRIES * TRB_SIZE <= EVENT_RING);
    const LINK_TRB: u64 = COMMAND_RING + COMMAND_SLOTS * TRB_SIZE;
    const PROBE_COMMANDS: u64 = EVENT_ENTRIES + 8;
    const IRQ_BIT: u64 = 1;
    const _: () = assert!(PROBE_COMMANDS >= COMMAND_ENTRIES && PROBE_COMMANDS >= EVENT_ENTRIES);

    const USBCMD: u64 = 0x00;
    const USBSTS: u64 = 0x04;
    const PAGESIZE: u64 = 0x08;
    const CRCR: u64 = 0x18;
    const DCBAAP: u64 = 0x30;
    const CONFIG: u64 = 0x38;
    const PORT_REGISTERS: u64 = 0x400;
    const PORT_STRIDE: u64 = 0x10;
    const DISCOVERY_NS: u64 = 750_000_000;
    /// Boot scan of the ports behind hubs: per tier about 100 ms power
    /// good, 100 ms debounce, reset and enumeration. Enough for a few tiers.
    // Three address attempts per port, each may wait out a 2 s EP0 timeout.
    const HUB_SCAN_NS: u64 = 10_000_000_000;
    const POWER_SETTLE_NS: u64 = 20_000_000;
    const RUN: u32 = 1;
    const INTERRUPT_ENABLE: u32 = 1 << 2;
    const HALTED: u32 = 1;
    const CONTROLLER_ERROR: u32 = (1 << 2) | (1 << 12);
    const CONTROLLER_NOT_READY: u32 = 1 << 11;
    const EVENT_INTERRUPT: u32 = 1 << 3;

    const IMAN: u64 = 0;
    const IMOD: u64 = 4;
    /// At most one interrupt per 100 us (in 250 ns units). A busy network adapter must stay far
    /// from the 256 interrupts per timer tick at which the kernel shuts a device off.
    const INTERRUPT_INTERVAL: u32 = 400;
    const ERSTSZ: u64 = 8;
    const ERSTBA: u64 = 0x10;
    const ERDP: u64 = 0x18;
    const EVENT_HANDLER_BUSY: u64 = 1 << 3;

    const LINK: u32 = 6;
    const TOGGLE_CYCLE: u32 = 1 << 1;
    const NO_OP_COMMAND: u32 = 23;
    const COMMAND_COMPLETION: u32 = 33;
    const PORT_STATUS_CHANGE: u32 = 34;
    const SUCCESS: u32 = 1;

    /// The commands this driver issues, by TRB type (xHCI 1.2, table 6-91), for the hardware log.
    fn command_name(kind: u32) -> &'static str {
        match kind {
            9 => "Enable Slot",
            10 => "Disable Slot",
            11 => "Address Device",
            12 => "Configure Endpoint",
            13 => "Evaluate Context",
            14 => "Reset Endpoint",
            15 => "Stop Endpoint",
            16 => "Set TR Dequeue Pointer",
            17 => "Reset Device",
            _ => "?",
        }
    }

    struct Registers {
        device: Handle,
        /// One bit per page.
        mapped: [u64; MMIO_PAGES as usize / 64],
    }

    impl Registers {
        fn is_mapped(&self, page: u64) -> bool {
            self.mapped[page as usize / 64] & (1 << (page % 64)) != 0
        }

        fn map_register(&mut self, offset: u64) -> Result<(), &'static str> {
            let page = offset / PAGE;
            if !offset.is_multiple_of(4) || page >= MMIO_PAGES {
                report(format_args!(
                    "xhci-driver: register offset {offset:#x} outside the {} KiB BAR0 window\n",
                    MMIO_PAGES * PAGE / 1024
                ));
                return Err("unsupported register offset");
            }
            if !self.is_mapped(page) {
                // SAFETY: this process reserves this virtual window for BAR0.
                unsafe {
                    libtoren::pci_map_mmio(
                        self.device,
                        0,
                        page * PAGE,
                        libtoren::window(BAR_VA) + page * PAGE,
                        PAGE,
                    )
                }
                .map_err(|error| {
                    report(format_args!(
                        "xhci-driver: BAR0 offset={:#x} mapping failed: {error:?}\n",
                        page * PAGE
                    ));
                    "BAR mapping denied"
                })?;
                self.mapped[page as usize / 64] |= 1 << (page % 64);
            }
            Ok(())
        }

        fn read(&self, offset: u64) -> u32 {
            assert!(offset.is_multiple_of(4) && offset / PAGE < MMIO_PAGES);
            assert!(self.is_mapped(offset / PAGE));
            // SAFETY: this aligned register is in a capability-mapped BAR page.
            unsafe {
                core::ptr::without_provenance::<u32>((libtoren::window(BAR_VA) + offset) as usize)
                    .read_volatile()
            }
        }

        fn write(&self, offset: u64, value: u32) {
            assert!(offset.is_multiple_of(4) && offset / PAGE < MMIO_PAGES);
            assert!(self.is_mapped(offset / PAGE));
            // SAFETY: this aligned register is in a writable BAR page.
            unsafe {
                core::ptr::without_provenance_mut::<u32>(
                    (libtoren::window(BAR_VA) + offset) as usize,
                )
                .write_volatile(value)
            };
        }

        fn write_pair(&self, offset: u64, value: u64) {
            self.write(offset, value as u32);
            self.write(offset + 4, (value >> 32) as u32);
        }
    }

    fn endpoint_dma_offset(offset: u64) -> bool {
        (endpoint0::DMA_OFFSET
            ..endpoint0::DMA_OFFSET
                + u64::from(endpoint0::DMA_PAGES) * PAGE * endpoint0::MAX_SLOTS as u64)
            .contains(&offset)
            || (STORAGE_DMA_OFFSET..STORAGE_DMA_OFFSET + u64::from(storage::MAX_DISKS) * PAGE)
                .contains(&offset)
            || (NET_DMA_OFFSET..NET_DMA_OFFSET + PAGE).contains(&offset)
            || (USB_DMA_OFFSET..USB_DMA_OFFSET + PAGE).contains(&offset)
    }

    fn dma_write(offset: u64, value: u32) {
        assert!(offset.is_multiple_of(4) && (offset < 2 * PAGE || endpoint_dma_offset(offset)));
        // SAFETY: the caller initializes the mapped DMA structures and
        // publishes shared entries with their cycle bits.
        unsafe {
            core::ptr::without_provenance_mut::<u32>((libtoren::window(DMA_VA) + offset) as usize)
                .write_volatile(value)
        };
    }

    fn dma_write_pair(offset: u64, value: u64) {
        dma_write(offset, value as u32);
        dma_write(offset + 4, (value >> 32) as u32);
    }

    fn map_dma(device: Handle, offset: u64, pages: u32) -> Result<u64, &'static str> {
        // SAFETY: these non-overlapping ranges are reserved for DMA. Device
        // addresses are published only after initialization.
        unsafe {
            libtoren::pci_dma_alloc_map(
                device,
                libtoren::window(DMA_VA) + offset,
                u64::from(pages) * PAGE,
            )
        }
        .map_err(|error| {
            report(format_args!(
                "xhci-driver: DMA allocation error {error:?} for {pages} pages\n"
            ));
            "DMA allocation"
        })
    }

    fn prepare_scratchpads(device: Handle, count: u32) -> Result<(), &'static str> {
        if count == 0 {
            return Ok(());
        }
        let array = map_dma(device, SCRATCHPAD_ARRAY, 1)?;
        let mut index = 0;
        while index < count {
            let pages = scratchpad_chunk(count - index);
            let dma = map_dma(device, SCRATCHPAD_PAGES + u64::from(index) * PAGE, pages)?;
            for page in 0..pages {
                dma_write_pair(
                    SCRATCHPAD_ARRAY + 8 * u64::from(index + page),
                    dma + u64::from(page) * PAGE,
                );
            }
            index += pages;
        }
        dma_write_pair(DCBAA, array);
        Ok(())
    }

    /// One console write per message, so a line is never split by the
    /// shell's prompt or another program's output.
    pub(crate) fn report(args: fmt::Arguments<'_>) {
        struct Line {
            bytes: [u8; 256],
            len: usize,
        }
        impl Line {
            fn flush(&mut self) {
                if let Ok(text) = core::str::from_utf8(&self.bytes[..self.len]) {
                    let _ = debug_write(text);
                }
                self.len = 0;
            }
        }
        impl Write for Line {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                for c in text.chars() {
                    let mut utf8 = [0; 4];
                    let c = c.encode_utf8(&mut utf8).as_bytes();
                    if self.len + c.len() > self.bytes.len() {
                        self.flush();
                    }
                    self.bytes[self.len..self.len + c.len()].copy_from_slice(c);
                    self.len += c.len();
                }
                Ok(())
            }
        }
        let mut line = Line {
            bytes: [0; 256],
            len: 0,
        };
        let _ = line.write_fmt(args);
        line.flush();
    }

    fn dma_read(offset: u64) -> u32 {
        assert!(offset.is_multiple_of(4) && (offset < PAGE || endpoint_dma_offset(offset)));
        // SAFETY: aligned read of the shared DMA page. No references are formed.
        unsafe {
            core::ptr::without_provenance::<u32>((libtoren::window(DMA_VA) + offset) as usize)
                .read_volatile()
        }
    }

    fn run(start: Startup<'_>) -> u32 {
        libtoren::hwlog::refresh(0);
        match start
            .capability("pci-device")
            .ok_or("missing PCI capability")
            .and_then(|device| {
                probe(
                    device,
                    start.args(),
                    start.capability("input-source"),
                    start.capability("disk"),
                    start.capability("net-link"),
                    start.capability("usb-link"),
                )
            }) {
            Ok(()) => {
                let _ = debug_write("xhci-driver: command completion via MSI OK\n");
                let _ = debug_write("xhci-driver: both rings wrapped; controller halted\n");
                0
            }
            // Not a failure: the caller asks for one after the other until there is none.
            Err(NO_STORAGE) => 3,
            Err(error) => {
                report(format_args!("xhci-driver: FAIL {error}\n"));
                1
            }
        }
    }

    const NO_STORAGE: &str = "no such USB mass-storage device";

    // Keep enumeration and dispatch frames within the fixed user stack.
    #[inline(never)]
    fn probe(
        device: Handle,
        args: &str,
        keyboard: Option<Handle>,
        system_disk: Option<Handle>,
        network: Option<Handle>,
        guest: Option<Handle>,
    ) -> Result<(), &'static str> {
        // `storage <n>` (a log to a USB stick, docs/HWTEST.md): serve USB mass-storage device
        // number n over `disk` until its client is gone, then halt. No keyboard or mouse.
        let storage = match args.strip_prefix("storage ") {
            Some(number) => {
                let number = number.parse().map_err(|_| "storage mode needs a number")?;
                let disk = system_disk.ok_or("storage mode needs the disk capability")?;
                Some((disk, number))
            }
            None => None,
        };
        // `keyboard`: stay running after enumeration and feed boot keyboard
        // reports into the kernel's keyboard input (default boot).
        // `keyboard disk=...` (`crate::choose`): and serve one of the USB disks over `disk`.
        let (mode, wanted) = args.split_once(' ').unwrap_or((args, ""));
        let persistent = match (mode, keyboard) {
            ("keyboard", Some(keys)) => Some(keys),
            ("keyboard", None) => return Err("keyboard mode needs the input-source capability"),
            _ => None,
        };
        let system_disk = match (persistent, system_disk) {
            (Some(_), Some(disk)) => {
                let wanted = crate::choose::wanted(wanted).ok_or("which USB disk is not said")?;
                Some((disk, wanted))
            }
            _ => None,
        };
        if libtoren::pci_config_read(device, 8).map_err(|_| "PCI class")? >> 8 != 0x0c0330 {
            return Err("expected xHCI");
        }
        let mut regs = Registers {
            device,
            mapped: [0; _],
        };
        regs.map_register(0)?;
        let op = u64::from(regs.read(0) & 0xff);
        let structural = regs.read(4);
        let port_count = (structural >> 24) as usize;
        let hccparams1 = regs.read(0x10);
        let mut ports = RootPorts::new(op, port_count);
        if port_count > MAX_PORTS {
            report(format_args!(
                "xhci-driver: controller has {port_count} root ports, driving the first {MAX_PORTS}\n"
            ));
        }
        let doorbell = u64::from(regs.read(0x14) & !3);
        let runtime = u64::from(regs.read(0x18) & !31);
        let intr = runtime + 0x20;
        let ids = libtoren::pci_config_read(device, 0).map_err(|_| "PCI id")?;
        report(format_args!(
            "xhci-driver: controller {:04x}:{:04x} CAPLENGTH={op:#x} HCIVERSION={:#06x} DBOFF={doorbell:#x} RTSOFF={runtime:#x} xECP={:#x} ports={port_count}\n",
            ids & 0xffff,
            ids >> 16,
            regs.read(0) >> 16,
            u64::from(hccparams1 >> 16) * 4,
        ));
        hwlog!(
            "HCSPARAMS1={structural:#010x} HCSPARAMS2={:#010x} HCCPARAMS1={hccparams1:#010x}",
            regs.read(8)
        );
        if op < 0x20
            || !op.is_multiple_of(4)
            || doorbell < op + CONFIG + 4
            || runtime < op + CONFIG + 4
            || (runtime..intr + ERDP + 8).contains(&doorbell)
            || ports.overlaps(doorbell, doorbell + 8)
            || (runtime..intr + ERDP + 8).contains(&(doorbell + 4))
            || ports.overlaps(runtime, intr + ERDP + 8)
        {
            return Err("invalid controller layout");
        }
        for offset in [
            op + CONFIG,
            doorbell,
            doorbell + 4,
            intr + IMAN,
            intr + ERDP + 4,
        ] {
            regs.map_register(offset)?;
        }
        ports.protocols = protocols(u64::from(hccparams1 >> 16) * 4, port_count, |offset| {
            // Read only capability space, including capabilities placed
            // after the operational and runtime register blocks.
            if offset < 0x20
                || (op..op + CONFIG + 4).contains(&offset)
                || ports.overlaps(offset, offset + 4)
                || (runtime..intr + ERDP + 8).contains(&offset)
                || (doorbell..doorbell + 8).contains(&offset)
            {
                return Err("extended capability overlaps controller registers");
            }
            regs.map_register(offset)?;
            let value = regs.read(offset);
            if value == u32::MAX {
                return Err("extended capability read failed");
            }
            Ok(value)
        })?;
        ports.map(&mut regs)?;
        if structural & 0xff == 0
            || regs.read(op + PAGESIZE) & 1 == 0
            || regs.read(op + USBSTS) & (HALTED | CONTROLLER_NOT_READY | CONTROLLER_ERROR) != HALTED
        {
            return Err("unsupported controller state");
        }

        let scratchpads = scratchpad_count(regs.read(8));
        let slots_enabled = slots_beside(
            scratchpads,
            (structural & 0xff).min(endpoint0::MAX_SLOTS as u32),
            net::DMA_PAGES * u32::from(network.is_some())
                + forward::DMA_PAGES * u32::from(guest.is_some())
                + STORAGE_PAGES * u32::from(system_disk.is_some()),
        );
        if slots_enabled == 0 {
            return Err("scratchpads leave no DMA quota for an xHCI slot");
        }
        let dma = map_dma(device, 0, 1)?;
        prepare_scratchpads(device, scratchpads)?;
        // Before bus mastering, which DMA allocation requires to be off.
        // The keyboard works without the disk, so a lack of room for it is no reason to end.
        let room = system_disk.is_some() && dma_room(scratchpads, slots_enabled, STORAGE_PAGES);
        let (storage_dma, storage_data) = if storage.is_some() || room {
            (
                map_dma(device, STORAGE_DMA_OFFSET, storage::MAX_DISKS)?,
                map_dma(
                    device,
                    STORAGE_DATA_OFFSET,
                    (storage::DATA_BYTES / PAGE) as u32,
                )?,
            )
        } else {
            (0, 0)
        };
        if let Some((disk, _)) = system_disk
            && !room
        {
            report(format_args!(
                "xhci-driver: the controller leaves no DMA memory for a USB disk\n"
            ));
            let _ = disk.close();
        }
        let used = STORAGE_PAGES * u32::from(room);
        // Only with a way to hand frames on.
        let network = network.filter(|_| {
            persistent.is_some() && dma_room(scratchpads, slots_enabled, used + net::DMA_PAGES)
        });
        // The keyboard works without it.
        let net_dma = network
            .and_then(|_| map_dma(device, NET_DMA_OFFSET, net::DMA_PAGES).ok())
            .unwrap_or(0);
        // The driver VM, if there is one.
        let extra = used + net::DMA_PAGES * u32::from(net_dma != 0) + forward::DMA_PAGES;
        let usb_dma = guest
            .filter(|_| persistent.is_some() && dma_room(scratchpads, slots_enabled, extra))
            .and_then(|_| map_dma(device, USB_DMA_OFFSET, forward::DMA_PAGES).ok())
            .unwrap_or(0);
        let endpoint = Endpoint0 {
            net_dma,
            usb_dma,
            storage_dma,
            storage_data,
            storage_only: storage.is_some(),
            slot: 0,
            offset: endpoint0::DMA_OFFSET,
            dma: map_dma(
                device,
                endpoint0::DMA_OFFSET,
                endpoint0::DMA_PAGES * slots_enabled,
            )?,
            doorbell,
            context_size: if hccparams1 & (1 << 2) != 0 { 64 } else { 32 },
            wrap_probe: args == "ep0-wrap-probe",
            hci_version: (regs.read(0) >> 16) as u16,
            location: crate::hub::Location::default(),
            speed: 0,
        };
        dma_write_pair(ERST, dma + EVENT_RING);
        dma_write(ERST + 8, EVENT_ENTRIES as u32);
        dma_write_pair(LINK_TRB, dma + COMMAND_RING);
        fence(Ordering::SeqCst);

        // The controller can fetch the event segment table as soon as ERSTBA is set.
        let notify = Notification::create().map_err(|_| "notification")?;
        let irq = Notification(notify.handle());
        libtoren::pci_irq_bind(device, irq, IRQ_BIT).map_err(|_| "MSI binding")?;
        libtoren::pci_enable_bus_master(device).map_err(|_| "bus mastering")?;

        regs.write(op + CONFIG, slots_enabled);
        regs.write_pair(op + DCBAAP, dma + DCBAA);
        regs.write_pair(op + CRCR, (dma + COMMAND_RING) | 1);
        regs.write(intr + IMOD, INTERRUPT_INTERVAL);
        regs.write(intr + ERSTSZ, 1);
        regs.write_pair(intr + ERDP, dma + EVENT_RING);
        regs.write_pair(intr + ERSTBA, dma + ERST);

        regs.write(intr + IMAN, 2);
        regs.write(op + USBCMD, RUN | INTERRUPT_ENABLE);
        hwlog!("controller told to run: slots={slots_enabled} scratchpads={scratchpads}");

        let mut rings = Rings {
            command: Cursor::new(),
            event: Cursor::new(),
            dma,
            draining: false,
            quarantined: 0,
            command_available: true,
            runtime_command: None,
            command_base: COMMAND_RING,
            abort_deadline: None,
            deferred: [const { None }; DEFERRED],
            network_slot: 0,
            guest_slot: 0,
            disks: 0,
            return_on_wake: false,
        };
        let interrupts = EventRegisters {
            regs: &regs,
            op,
            intr,
            irq,
        };
        let result = (|| {
            wait_halted(&regs, op, false)?;
            for _ in 0..PROBE_COMMANDS {
                rings.issue(
                    &interrupts,
                    &mut ports,
                    doorbell,
                    0,
                    NO_OP_COMMAND << 10,
                    None,
                )?;
            }
            if !rings.command.wrapped || !rings.event.wrapped {
                return Err("ring wrap was not observed");
            }
            if endpoint.wrap_probe {
                // Publish a real command and leave its completion unconsumed.
                // QEMU may already have executed it when we force the timeout.
                let command =
                    rings.publish_command(&interrupts, doorbell, 0, NO_OP_COMMAND << 10)?;
                let expired = clock_get().map_err(|_| "clock")?;
                if rings
                    .complete(&interrupts, &mut ports, command, None, expired)
                    .is_ok()
                    || rings.abort_deadline.is_none()
                {
                    return Err("command timeout probe did not initiate abort");
                }
                rings.await_abort(&interrupts, &mut ports, deadline()?)?;
                rings.issue(
                    &interrupts,
                    &mut ports,
                    doorbell,
                    0,
                    NO_OP_COMMAND << 10,
                    None,
                )?;
                report(format_args!(
                    "xhci-driver: pending command timeout, abort and restart verified\n"
                ));

                // Hold the stop event in the event ring and force the
                // watchdog clock forward once CRR actually clears.
                rings.abort_command(&interrupts)?;
                let end = deadline()?;
                while regs.read(op + CRCR) & CRCR_RUNNING != 0 {
                    if clock_get().map_err(|_| "clock")? >= end {
                        return Err("watchdog probe could not stop command ring");
                    }
                    yield_now().map_err(|_| "watchdog probe yield")?;
                }
                let expired = rings
                    .abort_deadline
                    .ok_or("watchdog probe deadline missing")?;
                let replacement = if rings.command_base == COMMAND_RING {
                    COMMAND_RING_ALTERNATE
                } else {
                    COMMAND_RING
                };
                rings.check_abort_with(&interrupts, || Ok(expired), || regs.read(op + CRCR))?;
                let command =
                    rings.publish_command(&interrupts, doorbell, 0, NO_OP_COMMAND << 10)?;
                // A doorbell can resume the stopped ring at its old dequeue.
                // Require completion of the first TRB in the opposite segment.
                if command != rings.dma + replacement {
                    return Err("abort watchdog did not switch command ring segment");
                }
                rings.complete(&interrupts, &mut ports, command, None, deadline()?)?;
                report(format_args!(
                    "xhci-driver: abort watchdog restart verified\n"
                ));
            }
            // Before the first device: only a disk that is waited for is set up.
            if let Some((disk, wanted)) = system_disk
                && room
            {
                disk::start(disk, wanted, irq)?;
            }
            ports.power_up(&regs, hccparams1)?;
            let slots = endpoint0::slot_table()?;
            ports.discover(&interrupts, &mut rings, &endpoint, slots_enabled, slots)?;
            if let Some((disk, number)) = storage {
                let mut found = slots.iter_mut().flatten().filter(|s| s.is_storage());
                let Some(slot) = found.nth(number) else {
                    return Err(NO_STORAGE);
                };
                let mut usb = storage::Alone::open(&interrupts, &mut rings, &mut ports, slot)?;
                return crate::serve::serve(
                    core::slice::from_mut(&mut usb),
                    libtoren::Endpoint(disk),
                    "usb-storage",
                    crate::serve::Access::Serve,
                );
            }
            if persistent.is_some() {
                report(format_args!("xhci-driver: keyboard input active\n"));
            }
            ports.receive(
                &interrupts,
                &mut rings,
                slots,
                matches!(args, "hid-probe" | "ep0-wrap-probe" | "keyboard-boot-probe"),
                args == "hid-probe",
                args == "keyboard-boot-probe",
                persistent.map(|keys| Persistent {
                    endpoint: &endpoint,
                    slots_enabled,
                    keys,
                }),
                network.map(|service| net::Link::new(service, irq)),
                guest
                    .filter(|_| endpoint.usb_dma != 0)
                    .map(|service| forward::Guest::new(service, irq))
                    .transpose()?,
            )?;
            if endpoint.wrap_probe {
                let expired = clock_get().map_err(|_| "clock")?;
                rings.abort_deadline = Some(expired);
                let result = rings.check_abort_with(&interrupts, || Ok(expired), || CRCR_RUNNING);
                if result != Err("xHCI command abort did not stop the ring")
                    || regs.read(op + USBCMD) != 0
                {
                    return Err("abort watchdog did not clear USBCMD");
                }
                wait_halted(&regs, op, true)?;
                report(format_args!("xhci-driver: abort watchdog halt verified\n"));
            }
            Ok(())
        })();

        if result.is_err() {
            report(format_args!(
                "xhci-driver: USBSTS={:#010x} before halt\n",
                regs.read(op + USBSTS)
            ));
        }
        regs.write(op + USBCMD, 0);
        regs.write(intr + IMAN, 1);
        let halted = wait_halted(&regs, op, true);
        if let Err(error) = halted {
            report(format_args!(
                "xhci-driver: {error}; USBSTS={:#010x}\n",
                regs.read(op + USBSTS)
            ));
        }
        if result.is_err() && halted.is_ok() {
            let _ = debug_write("xhci-driver: controller halted after probe failure\n");
        }
        result.and(halted)
    }

    /// The default-boot driver: hotplug and keyboard input (`probe`).
    struct Persistent<'a> {
        endpoint: &'a Endpoint0,
        slots_enabled: u32,
        keys: Handle,
    }

    /// How long a full kernel key queue waits before the next try.
    const KEY_RETRY_NS: u64 = 20_000_000;

    fn push_keys(keys: Handle, backlog: &mut Backlog) -> bool {
        match backlog.flush(
            |batch| libtoren::input_push(keys, batch),
            |error| *error == libtoren::Error::WouldBlock,
        ) {
            Ok(remaining) => remaining,
            Err(error) => {
                report(format_args!(
                    "xhci-driver: keyboard input refused: {error:?}\n"
                ));
                false
            }
        }
    }

    fn push_pointer(source: Handle, dx: i32, dy: i32, wheel: i32, changed: u8, down: u8) {
        if (dx, dy, wheel, changed) == (0, 0, 0, 0) {
            return;
        }
        if let Err(error) = libtoren::pointer_push(source, dx, dy, wheel, changed, down) {
            report(format_args!(
                "xhci-driver: pointer input refused: {error:?}\n"
            ));
        }
    }

    struct RootPorts {
        start: u64,
        /// Ports driven (at most MAX_PORTS).
        count: u64,
        /// Port register sets the controller has (MaxPorts), for layout checks.
        registers: u64,
        protocols: [Protocol; MAX_PORTS],
        states: [PortState; MAX_PORTS],
        turns: Turns,
    }

    impl RootPorts {
        fn new(op: u64, count: usize) -> Self {
            Self {
                start: op + PORT_REGISTERS,
                count: count.min(MAX_PORTS) as u64,
                registers: count as u64,
                protocols: [Protocol::UNKNOWN; MAX_PORTS],
                states: [PortState::Detached; MAX_PORTS],
                turns: Turns::default(),
            }
        }

        fn overlaps(&self, start: u64, end: u64) -> bool {
            self.registers != 0
                && start < self.start + self.registers * PORT_STRIDE
                && self.start < end
        }

        fn addresses(&self) -> impl Iterator<Item = (u64, u64)> {
            (0..self.count).map(|index| (index + 1, self.start + index * PORT_STRIDE))
        }

        fn map(&self, regs: &mut Registers) -> Result<(), &'static str> {
            for (_, offset) in self.addresses() {
                regs.map_register(offset)?;
            }
            Ok(())
        }

        fn power_up(&self, regs: &Registers, hccparams1: u32) -> Result<(), &'static str> {
            if hccparams1 & PORT_POWER_CONTROL == 0 {
                return Ok(());
            }

            let mut changed = false;
            for (_, offset) in self.addresses() {
                let status = regs.read(offset);
                if status == u32::MAX {
                    return Err("root port status unavailable");
                }
                if let Some(value) = power_write(hccparams1, status) {
                    regs.write(offset, value);
                    // Flush the posted write before starting the settle delay.
                    let _ = regs.read(offset);
                    changed = true;
                }
            }
            if changed {
                let end = clock_get()
                    .map_err(|_| "clock")?
                    .saturating_add(POWER_SETTLE_NS);
                while clock_get().map_err(|_| "clock")? < end {
                    yield_now().map_err(|_| "port power wait yield")?;
                }
                for (_, offset) in self.addresses() {
                    let status = regs.read(offset);
                    if status == u32::MAX || status & PORT_POWER == 0 {
                        return Err("could not enable root port power");
                    }
                }
            }
            Ok(())
        }

        fn advance(
            &mut self,
            regs: &Registers,
            port: usize,
            event: bool,
        ) -> Result<u32, &'static str> {
            if port as u64 > self.count && port as u64 <= self.registers {
                // An untracked port (beyond MAX_PORTS): nothing to drive.
                return Ok(0);
            }
            if port == 0 || port as u64 > self.count {
                return Err("invalid port status change event");
            }
            let offset = self.start + (port as u64 - 1) * PORT_STRIDE;
            let status = drain_status(|write| match write {
                Some(value) => {
                    regs.write(offset, value);
                    0
                }
                None => regs.read(offset),
            })?;
            let now = clock_get().map_err(|_| "clock")?;
            let major = self.protocols[port - 1].major;
            if major == 2 && !self.turns.may_reset(port) {
                self.states[port - 1].wait_for_turn(now);
            }
            let before = self.states[port - 1];
            let failed_before = matches!(before, PortState::Failed);
            let action = self.states[port - 1].observe(major, status, now);
            let (from, to) = (before.name(), self.states[port - 1].name());
            if from != to {
                hwlog!("root port {port}: PORTSC={status:#010x} {from} -> {to}");
            }
            if matches!(
                self.states[port - 1],
                PortState::Detached | PortState::Failed
            ) {
                self.turns.done(port);
            }
            match action {
                Action::None => {
                    if !matches!(major, 2 | 3)
                        && !failed_before
                        && matches!(self.states[port - 1], PortState::Failed)
                    {
                        report(format_args!(
                            "xhci-driver: root port {port} device skipped: the controller names no USB 2 or 3 protocol for this port (usb_major={major})\n"
                        ));
                    }
                }
                Action::Reset(value) => {
                    if major == 2 {
                        self.turns.reset(port);
                    }
                    regs.write(offset, value)
                }
                Action::Ready => report(format_args!(
                    "xhci-driver: root port {port} USB {major} link ready\n"
                )),
                Action::ResetComplete => {
                    let source = if event {
                        "Port Status Change"
                    } else {
                        "PORTSC read"
                    };
                    report(format_args!(
                        "xhci-driver: root port {port} USB {major} reset complete via {source}\n"
                    ));
                }

                Action::Timeout => report(format_args!(
                    "xhci-driver: root port {port} USB {major} reset timed out\n"
                )),
            }
            Ok(status)
        }

        /// After an attempt to set up the device on `port`. One that is not used is turned off: it may still have
        /// address 0, or one that the controller gives to the next device.
        fn set_up(&mut self, regs: &Registers, port: usize, used: bool) {
            let offset = self.start + (port as u64 - 1) * PORT_STRIDE;
            if !used
                && self.protocols[port - 1].major == 2
                && let Some(value) = disable_write(regs.read(offset))
            {
                regs.write(offset, value);
                // The write is to be there before the next device is reset.
                let _ = regs.read(offset);
            }
            self.turns.done(port);
        }

        fn discover(
            &mut self,
            io: &EventRegisters<'_>,
            rings: &mut Rings,
            endpoint: &Endpoint0,
            slots_enabled: u32,
            slots: &mut endpoint0::Slots,
        ) -> Result<(), &'static str> {
            let count = self.count as usize;
            // USB 2 devices are reset and set up one after the other below.
            self.turns.scan(Some(0));
            for port in 1..=count {
                self.advance(io.regs, port, false)?;
            }
            debug_write("xhci-driver: root port observation started\n")
                .map_err(|_| "root port log failed")?;

            // Keep this probe bounded. A persistent driver will keep the
            // same event path active after publishing discovered devices.
            let end = clock_get()
                .map_err(|_| "clock")?
                .saturating_add(DISCOVERY_NS);
            loop {
                let now = clock_get().map_err(|_| "clock")?;
                if now >= end {
                    break;
                }
                let mut next = end;
                for port in 1..=count {
                    if self.states[port - 1].deadline().is_some_and(|at| now >= at) {
                        self.advance(io.regs, port, false)?;
                    }
                    if let Some(at) = self.states[port - 1].deadline() {
                        next = next.min(at);
                    }
                }
                if let Some(event) = rings.next_event(io, next)? {
                    self.advance(io.regs, event.port()?, true)?;
                }
            }

            for port in 1..=count {
                self.turns.scan(Some(port));
                if matches!(self.states[port - 1], PortState::Debounce(_)) {
                    self.reset_port(io, rings, port)?;
                }
                let status = self.advance(io.regs, port, false)?;
                if self.states[port - 1].recovery_pending() {
                    report(format_args!(
                        "xhci-driver: root port {port} deferred at end of scan: reset recovery pending\n"
                    ));
                }
                if matches!(self.states[port - 1], PortState::Ready) && status & CONNECTED != 0 {
                    let speed = (status >> 10) & 0x0f;
                    let major = self.protocols[port - 1].major;
                    report(format_args!(
                        "xhci-driver: root port {port} connected usb_major={major} speed_id={speed}\n"
                    ));
                    if slots.iter().flatten().count() >= slots_enabled as usize {
                        report(format_args!(
                            "xhci-driver: no available slot for root port {port}\n"
                        ));
                        self.set_up(io.regs, port, false);
                        continue;
                    }
                    let result = endpoint.enumerate(io, rings, self, port as u64, speed, slots);
                    self.set_up(io.regs, port, matches!(result, Ok(Some(_))));
                    match result {
                        Ok(_) => {}
                        // One port must not stop the scan of the others.
                        // Controller failures surface again on the next
                        // command or event.
                        Err(error) => report(format_args!(
                            "xhci-driver: root port {port} enumeration aborted: {error}\n"
                        )),
                    }
                }
            }
            self.turns.scan(Some(0));
            debug_write("xhci-driver: root port scan complete\n")
                .map_err(|_| "root port log failed")?;
            let result = self.scan_hubs(io, rings, endpoint, slots_enabled, slots);
            self.turns.scan(None);
            result
        }

        /// Enumerate what sits behind the hubs found at boot, including
        /// hubs behind hubs, before input or storage starts (bounded).
        #[inline(never)]
        fn scan_hubs(
            &mut self,
            io: &EventRegisters<'_>,
            rings: &mut Rings,
            endpoint: &Endpoint0,
            slots_enabled: u32,
            slots: &mut endpoint0::Slots,
        ) -> Result<(), &'static str> {
            if !slots.iter().flatten().any(endpoint0::ActiveSlot::is_hub) {
                return Ok(());
            }
            let end = clock_get()
                .map_err(|_| "clock")?
                .saturating_add(HUB_SCAN_NS);
            loop {
                let now = clock_get().map_err(|_| "clock")?;
                if hub::settled(slots) {
                    break;
                }
                if now >= end {
                    report(format_args!(
                        "xhci-driver: hub scan incomplete after {} ms\n",
                        HUB_SCAN_NS / 1_000_000
                    ));
                    break;
                }
                let mut wake = end;
                hub::service(
                    io,
                    rings,
                    self,
                    slots,
                    endpoint,
                    slots_enabled,
                    now,
                    &mut wake,
                );
                if wake <= now {
                    continue;
                }
                if let Some(event) = rings.next_event(io, wake)? {
                    match event.kind {
                        PORT_STATUS_CHANGE => self.handle_port_event(io, event),
                        endpoint0::TRANSFER_EVENT => rings.defer_transfer(event)?,
                        COMMAND_COMPLETION => rings.observe_abort(io, &event),
                        kind => report(format_args!(
                            "xhci-driver: ignoring event type {kind} during hub scan\n"
                        )),
                    }
                }
            }
            hub::retire_orphans(slots);
            debug_write("xhci-driver: hub scan complete\n").map_err(|_| "hub log failed")?;
            Ok(())
        }

        fn status(&self, regs: &Registers, port: usize) -> u32 {
            if port == 0 || port as u64 > self.count {
                return u32::MAX;
            }
            regs.read(self.start + (port as u64 - 1) * PORT_STRIDE)
        }

        /// Reset `port` again and wait until it is ready, at most 1 s.
        /// Returns the device speed, or `None` when the port did not come
        /// back (detached, failed or timed out).
        fn reset_port(
            &mut self,
            io: &EventRegisters<'_>,
            rings: &mut Rings,
            port: usize,
        ) -> Result<Option<u32>, &'static str> {
            let now = clock_get().map_err(|_| "clock")?;
            let end = now.saturating_add(1_000_000_000);
            self.states[port - 1] = match self.protocols[port - 1].major {
                3 => PortState::Link(now),
                _ => PortState::Debounce(now),
            };
            loop {
                let now = clock_get().map_err(|_| "clock")?;
                if self.states[port - 1].deadline().is_some_and(|at| now >= at) {
                    let status = self.advance(io.regs, port, false)?;
                    if matches!(self.states[port - 1], PortState::Ready) {
                        return Ok(Some((status >> 10) & 0x0f));
                    }
                }
                match self.states[port - 1] {
                    PortState::Ready => {
                        let status = self.advance(io.regs, port, false)?;
                        return Ok(Some((status >> 10) & 0x0f));
                    }
                    PortState::Detached | PortState::Failed => return Ok(None),
                    _ if now >= end => return Ok(None),
                    _ => {}
                }
                let next = self.states[port - 1]
                    .deadline()
                    .map_or(end, |at| at.min(end));
                if let Some(event) = rings.next_event(io, next)? {
                    match event.kind {
                        PORT_STATUS_CHANGE => self.handle_port_event(io, event),
                        endpoint0::TRANSFER_EVENT => rings.defer_transfer(event)?,
                        COMMAND_COMPLETION => rings.observe_abort(io, &event),
                        kind => report(format_args!(
                            "xhci-driver: ignoring event type {kind} during port reset\n"
                        )),
                    }
                }
            }
        }

        /// Resets `port` without waiting for it. Its device's slot goes, and `hotplug` finds the device again.
        fn start_over(&mut self, regs: &Registers, port: usize, now: u64) {
            if port == 0 || port as u64 > self.count {
                return;
            }
            let offset = self.start + (port as u64 - 1) * PORT_STRIDE;
            let major = self.protocols[port - 1].major;
            if major == 2 && !self.turns.may_reset(port) {
                // Another device has no address yet: the port's timer resets it after that one.
                if matches!(self.states[port - 1], PortState::Ready) {
                    self.states[port - 1] = PortState::Debounce(now);
                }
                return;
            }
            if let Action::Reset(value) =
                self.states[port - 1].start_over(major, regs.read(offset), now)
            {
                if major == 2 {
                    self.turns.reset(port);
                }
                regs.write(offset, value);
            }
        }

        fn handle_port_event(&mut self, io: &EventRegisters<'_>, event: Event) {
            let Ok(port) = event.port() else { return };
            if let Err(error) = self.advance(io.regs, port, true) {
                report(format_args!(
                    "xhci-driver: root port {port} change failed: {error}\n"
                ));
                if port != 0 && port as u64 <= self.count {
                    self.states[port - 1] = PortState::Failed;
                    self.turns.done(port);
                }
            }
        }

        /// Advance port timers and enumerate devices that arrived after the
        /// boot scan (or came back). One device at a time, and only while
        /// the command ring is idle.
        #[inline(never)]
        #[allow(clippy::too_many_arguments)]
        fn hotplug(
            &mut self,
            io: &EventRegisters<'_>,
            rings: &mut Rings,
            slots: &mut endpoint0::Slots,
            persistent: &Persistent<'_>,
            attempted: &mut [bool; MAX_PORTS],
            keyboards: &mut [Keyboard; endpoint0::MAX_SLOTS],
            now: u64,
            wake: &mut u64,
        ) {
            for port in 1..=self.count as usize {
                // Before the timers: a port that was reset can be ready again after them, with a device that is new.
                if !matches!(self.states[port - 1], PortState::Ready) || self.turns.is_waiting(port)
                {
                    attempted[port - 1] = false;
                }
                if self.states[port - 1].deadline().is_some_and(|at| now >= at)
                    && let Err(error) = self.advance(io.regs, port, false)
                {
                    report(format_args!(
                        "xhci-driver: root port {port} change failed: {error}\n"
                    ));
                    self.states[port - 1] = PortState::Failed;
                    self.turns.done(port);
                }
                if let Some(at) = self.states[port - 1].deadline() {
                    *wake = (*wake).min(at);
                }
            }
            if !rings.runtime_command_ready() || rings.abort_deadline.is_some() {
                return;
            }
            let Some(port) = (1..=self.count as usize).find(|&port| {
                !attempted[port - 1]
                    && matches!(self.states[port - 1], PortState::Ready)
                    && !slots.iter().flatten().any(|slot| slot.port() == port)
            }) else {
                return;
            };
            attempted[port - 1] = true;
            if slots.iter().flatten().count() >= persistent.slots_enabled as usize {
                report(format_args!(
                    "xhci-driver: no available slot for root port {port}\n"
                ));
                self.set_up(io.regs, port, false);
                return;
            }
            let status = match self.advance(io.regs, port, false) {
                Ok(status) => status,
                Err(error) => {
                    report(format_args!(
                        "xhci-driver: root port {port} change failed: {error}\n"
                    ));
                    self.states[port - 1] = PortState::Failed;
                    self.turns.done(port);
                    return;
                }
            };
            if !matches!(self.states[port - 1], PortState::Ready) || status & CONNECTED == 0 {
                return;
            }
            let speed = (status >> 10) & 0x0f;
            let major = self.protocols[port - 1].major;
            report(format_args!(
                "xhci-driver: root port {port} connected usb_major={major} speed_id={speed} (hotplug)\n"
            ));
            let result = persistent
                .endpoint
                .enumerate(io, rings, self, port as u64, speed, slots);
            self.set_up(io.regs, port, matches!(result, Ok(Some(_))));
            match result {
                Ok(Some(index)) => {
                    if let Some(active) = slots[index].as_mut() {
                        active.arm(io);
                    }
                    keyboards[index] = Keyboard::default();
                }
                Ok(None) => {}
                // A device that cannot be set up must not take the others
                // down; controller failures surface again in the main loop.
                Err(error) => report(format_args!(
                    "xhci-driver: root port {port} hotplug failed: {error}\n"
                )),
            }
            // Re-evaluate timers and slots before sleeping.
            *wake = now;
        }

        fn quarantine_slot(rings: &mut Rings, slot: endpoint0::ActiveSlot, reason: &str) {
            let id = slot.slot() as u32;
            // Retain the DMA mapping and DCBAA entry until controller shutdown.
            rings.quarantined |= 1 << id;
            rings.discard_slot_transfers(id);
            report(format_args!(
                "xhci-driver: slot {id} quarantined: {reason}\n"
            ));
        }

        #[inline(never)]
        #[allow(clippy::too_many_arguments)]
        fn receive(
            &mut self,
            io: &EventRegisters<'_>,
            rings: &mut Rings,
            slots: &mut endpoint0::Slots,
            probe: bool,
            exercise_timeout: bool,
            keyboard_probe: bool,
            persistent: Option<Persistent<'_>>,
            mut network: Option<net::Link>,
            mut guest: Option<&'static mut forward::Guest>,
        ) -> Result<(), &'static str> {
            if keyboard_probe
                && !slots
                    .iter()
                    .flatten()
                    .any(endpoint0::ActiveSlot::has_keyboard)
            {
                for slot in slots.iter_mut().filter_map(Option::take) {
                    slot.disable(io, rings, self, hid_deadline()?)?;
                }
                return Err("no boot keyboard endpoint found");
            }
            if probe && slots.iter().all(Option::is_none) {
                return Ok(());
            }
            let exercise_timeout = exercise_timeout
                && slots.iter().flatten().any(|slot| slot.port() == 3)
                && slots.iter().flatten().any(|slot| slot.port() == 5);
            let end = if keyboard_probe {
                clock_get()
                    .map_err(|_| "clock")?
                    .saturating_add(10_000_000_000)
            } else if probe {
                deadline()?
            } else {
                u64::MAX
            };
            for slot in slots.iter_mut().flatten() {
                slot.arm(io);
            }
            if keyboard_probe {
                report(format_args!(
                    "USB probe: press and release a key now (10 seconds)\n"
                ));
            }
            let disks = persistent
                .as_ref()
                .is_some_and(|p| p.endpoint.storage_dma != 0);
            let mut key_seen = false;
            let mut isolation_verified = false;
            let mut keyboards: [Keyboard; endpoint0::MAX_SLOTS] = Default::default();
            let mut pointer = Pointer::<{ endpoint0::MAX_SLOTS }>::default();
            let mut backlog = Backlog::default();
            let mut backlog_retry = None;
            // Ports already enumerated (or tried) while their device stays.
            let mut attempted = [false; MAX_PORTS];
            for (port, state) in self.states[..self.count as usize].iter().enumerate() {
                attempted[port] = matches!(state, PortState::Ready);
            }
            loop {
                let now = clock_get().map_err(|_| "clock")?;
                rings.check_abort(io)?;
                if let Some(command) = rings.runtime_command
                    && now >= command.end
                {
                    rings.runtime_command = None;
                    rings.abort_command(io)?;
                    if let Some(slot) = slots[command.slot as usize - 1].as_mut() {
                        slot.queue_retirement();
                        if command.disable {
                            slot.note_disable_timeout();
                        }
                    }
                }

                let mut wake = if now < end { end } else { u64::MAX };
                hub::retire_orphans(slots);
                for entry in slots.iter_mut() {
                    let Some(slot) = entry.as_mut() else { continue };
                    if now >= end || !matches!(self.states[slot.port() - 1], PortState::Ready) {
                        slot.queue_retirement();
                    }
                    if slot.next_recovery_deadline().is_some_and(|end| now >= end) {
                        if slot.held_probe() {
                            report(format_args!(
                                "xhci-driver: injected mouse recovery expired\n"
                            ));
                        }
                        slot.queue_retirement();
                    }
                    if slot.retiring() {
                        // Queued retirement gets its deadline only upon submission.
                        // Keep DMA pinned while a previous command abort is pending.
                        if rings.runtime_command_ready() {
                            if slot.disable_exhausted() {
                                Self::quarantine_slot(
                                    rings,
                                    entry.take().unwrap(),
                                    "Disable Slot timed out twice",
                                );
                            } else {
                                slot.submit_disable(io, rings, hid_deadline()?)?;
                            }
                        }
                    } else if let Err(error) = slot.advance_recovery(io, rings, self) {
                        report(format_args!("xhci-driver: HID recovery failed: {error}\n"));
                        slot.queue_retirement();
                        // Revisit this entry to submit retirement before sleeping.
                        wake = wake.min(now);
                    } else if let Some(end) = slot.next_recovery_deadline() {
                        wake = wake.min(end);
                    }
                }

                if let Some(persistent) = &persistent {
                    self.hotplug(
                        io,
                        rings,
                        slots,
                        persistent,
                        &mut attempted,
                        &mut keyboards,
                        now,
                        &mut wake,
                    );
                    if let Some(index) = hub::service(
                        io,
                        rings,
                        self,
                        slots,
                        persistent.endpoint,
                        persistent.slots_enabled,
                        now,
                        &mut wake,
                    ) && let Some(slot) = slots[index].as_mut()
                    {
                        slot.arm(io);
                        keyboards[index] = Keyboard::default();
                    }
                    for (index, keyboard) in keyboards.iter_mut().enumerate() {
                        let live = slots[index].as_ref().is_some_and(|slot| !slot.retiring());
                        if !live && pointer.holding(index) {
                            let (changed, down) = pointer.set(index, None);
                            push_pointer(persistent.keys, 0, 0, 0, changed, down);
                        }
                        if !live {
                            if keyboard.holding() && !backlog.add(keyboard.release_all().as_slice())
                            {
                                report(format_args!(
                                    "xhci-driver: key backlog full, releases dropped\n"
                                ));
                            }
                            continue;
                        }
                        // Repeat only when the kernel keeps up, as a held key
                        // must not fill its queue.
                        if let Some(key) = keyboard.repeat_due(now)
                            && backlog.is_empty()
                        {
                            backlog.add(&[key]);
                        }
                        if let Some(at) = keyboard.next_repeat() {
                            wake = wake.min(at);
                        }
                    }
                    if !backlog.is_empty() && backlog_retry.is_none_or(|at| now >= at) {
                        backlog_retry = push_keys(persistent.keys, &mut backlog)
                            .then(|| now.saturating_add(KEY_RETRY_NS));
                    }
                    if let Some(at) = backlog_retry {
                        wake = wake.min(at);
                    }
                }

                if let Some(network) = &mut network {
                    network.service(io, slots, now, &mut wake);
                }
                if let Some(guest) = &mut guest {
                    guest.service(io, rings, self, slots, now, &mut wake);
                }
                if disks {
                    disk::service(io, rings, self, slots);
                }

                if probe && slots.iter().all(Option::is_none) {
                    if keyboard_probe && !key_seen {
                        return Err("no keyboard input received");
                    }
                    if exercise_timeout && !isolation_verified {
                        return Err("keyboard did not progress during mouse recovery");
                    }
                    return Ok(());
                }
                if let Some(command) = rings.runtime_command {
                    wake = wake.min(command.end);
                }
                if let Some(abort) = rings.abort_deadline {
                    wake = wake.min(abort);
                }
                let event = if let Some(event) = rings.take_deferred() {
                    event
                } else if disks && disk::is_waiting() {
                    // Its wake-up may have come while something else was waited for.
                    continue;
                } else {
                    // `net-service` wakes this loop too, but never one that waits for an answer.
                    rings.return_on_wake = true;
                    let event = rings.next_event(io, wake);
                    rings.return_on_wake = false;
                    let Some(event) = event? else { continue };
                    event
                };
                match event.kind {
                    endpoint0::TRANSFER_EVENT => {
                        let Some(entry) = event
                            .slot
                            .checked_sub(1)
                            .and_then(|index| slots.get_mut(index as usize))
                        else {
                            continue;
                        };
                        let Some(slot) = entry.as_mut() else { continue };
                        if slot.is_storage() {
                            disk::complete(slot, &event);
                            continue;
                        }
                        if slot.is_guest() {
                            if let Some(guest) = &mut guest {
                                guest.complete(&event);
                            }
                            continue;
                        }
                        if !matches!(event.code, SUCCESS | endpoint0::SHORT_PACKET) {
                            hwlog!(
                                "slot {} endpoint {}: transfer code={} residual={}",
                                event.slot,
                                event.endpoint,
                                event.code,
                                event.residual
                            );
                        }
                        if slot.network_endpoint(event.endpoint) {
                            if let Err(error) = slot.complete_network(io, &event, &mut network) {
                                report(format_args!("xhci-driver: {error}\n"));
                                slot.queue_retirement();
                            }
                            continue;
                        }
                        let keyboard = keyboard_probe && slot.keyboard_endpoint(event.endpoint);
                        let index = slot.slot() - 1;
                        let result = slot.complete_report(io, event, exercise_timeout);
                        if let Some(state) = slot.take_keyboard_report()
                            && let Some(persistent) = &persistent
                        {
                            let now = clock_get().map_err(|_| "clock")?;
                            let batch = keyboards[index].report(&state, now);
                            if let Some(usage) = keyboards[index].take_unmapped() {
                                report(format_args!(
                                    "xhci-driver: key usage {usage:#04x} has no console code\n"
                                ));
                            }
                            if !batch.is_empty() {
                                if !backlog.add(batch.as_slice()) {
                                    report(format_args!(
                                        "xhci-driver: key backlog full, report dropped\n"
                                    ));
                                }
                                if backlog_retry.is_none() {
                                    backlog_retry = push_keys(persistent.keys, &mut backlog)
                                        .then(|| now.saturating_add(KEY_RETRY_NS));
                                }
                            }
                        }
                        if let Some((mouse, wheel)) = slot.take_mouse_report()
                            && let Some(persistent) = &persistent
                        {
                            let (changed, down) = pointer.set(index, Some(mouse.buttons));
                            push_pointer(
                                persistent.keys,
                                i32::from(mouse.x),
                                i32::from(mouse.y),
                                i32::from(wheel),
                                changed,
                                down,
                            );
                        }
                        match result {
                            Ok(true) if keyboard => {
                                if !key_seen {
                                    report(format_args!("USB probe: keyboard report received\n"));
                                }
                                key_seen = true;
                            }
                            Ok(true)
                                if exercise_timeout && slot.port() == 3 && !isolation_verified =>
                            {
                                if slots
                                    .iter()
                                    .flatten()
                                    .any(endpoint0::ActiveSlot::held_probe)
                                {
                                    isolation_verified = true;
                                    report(format_args!(
                                        "xhci-driver: keyboard progressed during mouse recovery\n"
                                    ));
                                }
                            }
                            Ok(_) => {}
                            Err(error) => {
                                report(format_args!(
                                    "xhci-driver: HID reception failed: {error}\n"
                                ));
                                slot.queue_retirement();
                            }
                        }
                    }
                    PORT_STATUS_CHANGE => self.handle_port_event(io, event),
                    COMMAND_COMPLETION => {
                        rings.observe_abort(io, &event);
                        let Some(command) = rings.finish_runtime(&event) else {
                            continue;
                        };
                        let entry = &mut slots[command.slot as usize - 1];
                        if event.slot != command.slot || event.code != SUCCESS {
                            if command.disable {
                                if let Some(slot) = entry.take() {
                                    Self::quarantine_slot(rings, slot, "Disable Slot failed");
                                }
                            } else if let Some(slot) = entry.as_mut() {
                                slot.queue_retirement();
                            }
                        } else if command.disable {
                            if let Some(slot) = entry.take() {
                                slot.retired(rings);
                            }
                        } else if let Some(slot) = entry.as_mut()
                            && !slot.retiring()
                            && let Err(error) = slot.recovery_command_complete(io)
                        {
                            report(format_args!(
                                "xhci-driver: HID recovery completion failed: {error}\n"
                            ));
                            slot.queue_retirement();
                        }
                    }
                    kind => report(format_args!(
                        "xhci-driver: ignoring event type {kind} during HID reception\n"
                    )),
                }
            }
        }
    }

    fn hid_deadline() -> Result<u64, &'static str> {
        Ok(clock_get()
            .map_err(|_| "clock")?
            .saturating_add(150_000_000))
    }

    fn deadline() -> Result<u64, &'static str> {
        Ok(clock_get()
            .map_err(|_| "clock")?
            .saturating_add(2_000_000_000))
    }

    fn wait_halted(regs: &Registers, op: u64, halted: bool) -> Result<(), &'static str> {
        let end = deadline()?;
        loop {
            let status = regs.read(op + USBSTS);
            if (status & HALTED != 0) == halted {
                return Ok(());
            }
            if !halted && status & CONTROLLER_ERROR != 0 {
                return Err("controller error during start");
            }
            if clock_get().map_err(|_| "clock")? >= end {
                return Err(if halted {
                    "controller did not halt"
                } else {
                    "controller did not start"
                });
            }
            yield_now().map_err(|_| "controller wait yield")?;
        }
    }

    struct EventRegisters<'a> {
        regs: &'a Registers,
        op: u64,
        intr: u64,
        irq: Notification,
    }

    struct Event {
        kind: u32,
        pointer: u64,
        code: u32,
        residual: u32,
        slot: u32,
        endpoint: u32,
    }

    impl Event {
        fn port(&self) -> Result<usize, &'static str> {
            if self.kind == PORT_STATUS_CHANGE && self.code == SUCCESS {
                Ok(((self.pointer >> 24) & 0xff) as usize)
            } else {
                report(format_args!(
                    "xhci-driver: event type={} completion={} pointer={:#x}\n",
                    self.kind, self.code, self.pointer,
                ));
                Err("unexpected xHCI event")
            }
        }
    }

    #[derive(Clone, Copy)]
    struct RuntimeCommand {
        pointer: u64,
        slot: u32,
        end: u64,
        disable: bool,
    }

    struct Rings {
        command: Cursor,
        event: Cursor,
        dma: u64,
        draining: bool,
        quarantined: u32,
        command_available: bool,
        runtime_command: Option<RuntimeCommand>,
        command_base: u64,
        abort_deadline: Option<u64>,
        deferred: [Option<Event>; DEFERRED],
        /// The slot of the network adapter, which owns the one network DMA range; 0 = none.
        network_slot: u32,
        /// The same for the driver VM's device.
        guest_slot: u32,
        /// How many storage devices have got a DMA page.
        disks: u32,
        /// Whether a wake-up by `net-service` ends `next_event`.
        return_on_wake: bool,
    }

    /// Every transfer that can end while something else is waited for.
    const DEFERRED: usize =
        endpoint0::MAX_SLOTS * 2 + net::TRANSFERS + forward::TRANSFERS + storage::TRANSFERS;
    const _: () = assert!(DEFERRED < EVENT_ENTRIES as usize);

    impl Rings {
        fn defer_transfer(&mut self, event: Event) -> Result<(), &'static str> {
            if self.quarantined.checked_shr(event.slot).unwrap_or(0) & 1 != 0 {
                return Ok(());
            }
            let entry = self
                .deferred
                .iter_mut()
                .find(|entry| entry.is_none())
                .ok_or("pending HID transfer queue full")?;
            *entry = Some(event);
            Ok(())
        }

        fn discard_slot_transfers(&mut self, slot: u32) {
            if self.quarantined.checked_shr(slot).unwrap_or(0) & 1 == 0 {
                for owner in [&mut self.network_slot, &mut self.guest_slot] {
                    if *owner == slot {
                        *owner = 0;
                    }
                }
            }
            self.keep_deferred(|event| event.slot != slot);
        }

        fn discard_endpoint_transfers(&mut self, slot: u32, endpoint: u32) {
            self.keep_deferred(|event| (event.slot, event.endpoint) != (slot, endpoint));
        }

        #[inline(never)]
        fn keep_deferred(&mut self, keep: impl Fn(&Event) -> bool) {
            // In place: a copy of the queue is too much for the stack here, below the enumeration of
            // a device.
            let mut kept = 0;
            for index in 0..DEFERRED {
                if let Some(event) = self.deferred[index].take()
                    && keep(&event)
                {
                    self.deferred[kept] = Some(event);
                    kept += 1;
                }
            }
        }

        fn take_deferred(&mut self) -> Option<Event> {
            let event = self.deferred[0].take()?;
            self.deferred.rotate_left(1);
            Some(event)
        }

        fn issue(
            &mut self,
            io: &EventRegisters<'_>,
            ports: &mut RootPorts,
            doorbell: u64,
            parameter: u64,
            control: u32,
            retiring_ep0: Option<endpoint0::RetiringTransfers>,
        ) -> Result<u32, &'static str> {
            self.issue_until(
                io,
                ports,
                doorbell,
                parameter,
                control,
                retiring_ep0,
                deadline()?,
            )
        }

        #[allow(clippy::too_many_arguments)]
        fn issue_until(
            &mut self,
            io: &EventRegisters<'_>,
            ports: &mut RootPorts,
            doorbell: u64,
            parameter: u64,
            control: u32,
            retiring_ep0: Option<endpoint0::RetiringTransfers>,
            end: u64,
        ) -> Result<u32, &'static str> {
            self.await_abort(io, ports, end)?;
            if clock_get().map_err(|_| "clock")? >= end {
                return Err("xHCI command deadline expired");
            }
            let command = self.publish_command(io, doorbell, parameter, control)?;
            self.complete(io, ports, command, retiring_ep0, end)
        }

        fn runtime_command_ready(&self) -> bool {
            self.runtime_command.is_none() && self.command_available
        }

        fn submit_runtime(
            &mut self,
            io: &EventRegisters<'_>,
            doorbell: u64,
            slot: u32,
            parameter: u64,
            control: u32,
            end: u64,
        ) -> Result<(), &'static str> {
            let pointer = self.publish_command(io, doorbell, parameter, control)?;
            self.runtime_command = Some(RuntimeCommand {
                pointer,
                slot,
                end,
                disable: (control >> 10) & 0x3f == endpoint0::DISABLE_SLOT,
            });
            Ok(())
        }

        fn finish_runtime(&mut self, event: &Event) -> Option<RuntimeCommand> {
            let command = self.runtime_command?;
            if event.pointer != command.pointer
                || matches!(event.code, COMMAND_ABORTED | COMMAND_RING_STOPPED)
            {
                return None;
            }
            self.command_available = true;
            self.runtime_command.take()
        }

        fn publish_command(
            &mut self,
            io: &EventRegisters<'_>,
            doorbell: u64,
            parameter: u64,
            control: u32,
        ) -> Result<u64, &'static str> {
            if !self.command_available {
                return Err("xHCI command ring unavailable");
            }
            let offset = self.command_base + self.command.index * TRB_SIZE;
            if self.command.index + 1 == COMMAND_SLOTS {
                // Publish the link before the preceding command. The link
                // returns the controller to slot zero with the opposite cycle.
                dma_write(
                    self.command_base + COMMAND_SLOTS * TRB_SIZE + 12,
                    (LINK << 10) | TOGGLE_CYCLE | self.command.cycle,
                );
            }
            dma_write_pair(offset, parameter);
            dma_write(offset + 8, 0);
            fence(Ordering::Release);
            dma_write(offset + 12, control | self.command.cycle);
            fence(Ordering::SeqCst);
            // Reuse the command ring only after a matched completion.
            // A timeout or transport error can leave the last TRB live.
            self.command_available = false;
            let kind = (control >> 10) & 0x3f;
            // The start sends many of these to try the rings.
            if kind != NO_OP_COMMAND {
                hwlog!(
                    "command {}: slot={} endpoint={}",
                    command_name(kind),
                    control >> 24,
                    (control >> 16) & 0x1f
                );
            }
            io.regs.write(doorbell, 0);
            self.command.advance(COMMAND_SLOTS);
            Ok(self.dma + offset)
        }

        /// Whether the controller has written an event that is not read yet.
        fn event_waits(&self) -> bool {
            dma_read(EVENT_RING + self.event.index * TRB_SIZE + 12) & 1 == self.event.cycle
        }

        /// The next event, also one that came before `end` and is only found after it.
        fn next_event(
            &mut self,
            io: &EventRegisters<'_>,
            end: u64,
        ) -> Result<Option<Event>, &'static str> {
            loop {
                if self.draining {
                    let event = EVENT_RING + self.event.index * TRB_SIZE;
                    let control = dma_read(event + 12);
                    if control & 1 == self.event.cycle {
                        fence(Ordering::Acquire);
                        let status = dma_read(event + 8);
                        let event = Event {
                            kind: (control >> 10) & 0x3f,
                            pointer: u64::from(dma_read(event))
                                | (u64::from(dma_read(event + 4)) << 32),
                            code: status >> 24,
                            residual: status & 0x00ff_ffff,
                            slot: control >> 24,
                            endpoint: (control >> 16) & 0x1f,
                        };
                        if event.kind == COMMAND_COMPLETION && event.code != SUCCESS {
                            hwlog!("command failed: slot={} code={}", event.slot, event.code);
                        }
                        self.event.advance(EVENT_ENTRIES);
                        let next = self.dma + EVENT_RING + self.event.index * TRB_SIZE;
                        // Leaves EHB set: no new interrupt while this drain goes on, as in
                        // Linux. The end of the drain clears it.
                        io.regs.write_pair(io.intr + ERDP, next);
                        return Ok(Some(event));
                    }
                    self.draining = false;
                    // DOS-165: an event can be consumed by this drain before
                    // the controller sets IP and EHB for it. Its MSI then
                    // wakes a drain that finds nothing, and EHB stays set, so
                    // the interrupter never fires again. Clear EHB whenever a
                    // drain ends, as Linux does after every interrupt. If an
                    // event arrived meanwhile, ERDP != enqueue re-raises IP.
                    let current = self.dma + EVENT_RING + self.event.index * TRB_SIZE;
                    io.regs
                        .write_pair(io.intr + ERDP, current | EVENT_HANDLER_BUSY);
                }

                let now = clock_get().map_err(|_| "clock")?;
                libtoren::hwlog::refresh(now);
                if now >= end {
                    // What waits for an answer would otherwise never see it, if something else is always due (DOS-369).
                    if self.event_waits() {
                        self.draining = true;
                        continue;
                    }
                    return Ok(None);
                }
                let wait = if end == u64::MAX {
                    Deadline::Never
                } else {
                    Deadline::At(end)
                };
                let bits = match io.irq.wait(wait) {
                    Ok(bits) => bits,
                    Err(libtoren::Error::TimedOut) => return Ok(None),
                    Err(error) => {
                        report(format_args!("xhci-driver: MSI wait error {error:?}\n"));
                        return Err("MSI wait failed");
                    }
                };
                if bits & IRQ_BIT == 0 {
                    // `net-service` can set any bit. None of them may stop the keyboard.
                    if self.return_on_wake {
                        return Ok(None);
                    }
                    continue;
                }
                if io.regs.read(io.op + USBSTS) & CONTROLLER_ERROR != 0 {
                    return Err("controller error");
                }
                io.regs.write(io.op + USBSTS, EVENT_INTERRUPT);
                io.regs.write(io.intr + IMAN, 3);
                self.draining = true;
            }
        }

        fn abort_command(&mut self, io: &EventRegisters<'_>) -> Result<(), &'static str> {
            self.command_available = false;
            self.abort_deadline = Some(
                clock_get()
                    .map_err(|_| "clock")?
                    .saturating_add(ABORT_TIMEOUT_NS),
            );
            // The pointer and RCS are ignored while CRR is set. Write the
            // current segment address as well for split-register controllers.
            io.regs.write_pair(
                io.op + CRCR,
                (self.dma + self.command_base) | u64::from(CRCR_ABORT),
            );
            Ok(())
        }

        fn check_abort(&mut self, io: &EventRegisters<'_>) -> Result<(), &'static str> {
            self.check_abort_with(
                io,
                || clock_get().map_err(|_| "clock"),
                || io.regs.read(io.op + CRCR),
            )
        }

        fn check_abort_with(
            &mut self,
            io: &EventRegisters<'_>,
            now: impl FnOnce() -> Result<u64, &'static str>,
            crcr: impl FnOnce() -> u32,
        ) -> Result<(), &'static str> {
            let Some(end) = self.abort_deadline else {
                return Ok(());
            };
            let now = now()?;
            if now < end {
                return Ok(());
            }
            match crate::layout::abort_timeout(now, end, crcr() & CRCR_RUNNING != 0) {
                crate::layout::AbortTimeout::Wait => {}
                crate::layout::AbortTimeout::Restart => {
                    report(format_args!(
                        "xhci-driver: command ring stopped without completion event\n"
                    ));
                    self.restart_command_ring(io);
                }
                crate::layout::AbortTimeout::Halt => {
                    io.regs.write(io.op + USBCMD, 0);
                    // The caller confirms halted status before cleanup.
                    return Err("xHCI command abort did not stop the ring");
                }
            }
            Ok(())
        }

        fn observe_abort(&mut self, io: &EventRegisters<'_>, event: &Event) {
            if self.abort_deadline.is_none()
                || event.code != COMMAND_RING_STOPPED
                || io.regs.read(io.op + CRCR) & CRCR_RUNNING != 0
            {
                return;
            }
            self.restart_command_ring(io);
        }

        fn restart_command_ring(&mut self, io: &EventRegisters<'_>) {
            // The stop event fences the old ring. Use another segment so
            // any delayed completion has a different command TRB address.
            self.command_base = if self.command_base == COMMAND_RING {
                COMMAND_RING_ALTERNATE
            } else {
                COMMAND_RING
            };
            for offset in
                (self.command_base..self.command_base + COMMAND_ENTRIES * TRB_SIZE).step_by(4)
            {
                dma_write(offset, 0);
            }
            dma_write_pair(
                self.command_base + COMMAND_SLOTS * TRB_SIZE,
                self.dma + self.command_base,
            );
            self.command = Cursor::new();
            fence(Ordering::SeqCst);
            io.regs
                .write_pair(io.op + CRCR, (self.dma + self.command_base) | 1);
            self.command_available = true;
            self.abort_deadline = None;
        }

        fn await_abort(
            &mut self,
            io: &EventRegisters<'_>,
            ports: &mut RootPorts,
            end: u64,
        ) -> Result<(), &'static str> {
            self.check_abort(io)?;
            while let Some(abort) = self.abort_deadline {
                let wake = end.min(abort);
                if clock_get().map_err(|_| "clock")? >= wake {
                    break;
                }
                let Some(event) = self.next_event(io, wake)? else {
                    break;
                };
                match event.kind {
                    COMMAND_COMPLETION => self.observe_abort(io, &event),
                    endpoint0::TRANSFER_EVENT => self.defer_transfer(event)?,
                    PORT_STATUS_CHANGE => ports.handle_port_event(io, event),
                    _ => {}
                }
            }
            self.check_abort(io)?;
            if self.abort_deadline.is_some() {
                Err("xHCI command abort pending")
            } else {
                Ok(())
            }
        }

        fn complete(
            &mut self,
            io: &EventRegisters<'_>,
            ports: &mut RootPorts,
            command: u64,
            retiring_ep0: Option<endpoint0::RetiringTransfers>,
            end: u64,
        ) -> Result<u32, &'static str> {
            while clock_get().map_err(|_| "clock")? < end {
                let Some(event) = self.next_event(io, end)? else {
                    break;
                };
                if event.kind == COMMAND_COMPLETION {
                    if matches!(event.code, COMMAND_RING_STOPPED | COMMAND_ABORTED)
                        || event.pointer != command
                    {
                        continue;
                    }
                    if event.pointer == command {
                        self.command_available = true;
                        if event.code == SUCCESS {
                            return Ok(event.slot);
                        }
                    }
                    report(format_args!(
                        "xhci-driver: command completion={} pointer={:#x} expected={command:#x}\n",
                        event.code, event.pointer,
                    ));
                    return Err("unexpected xHCI completion");
                }
                if retiring_ep0.is_some_and(|first| endpoint0::is_retiring_transfer(&event, first))
                {
                    report(format_args!(
                        "xhci-driver: drained late transfer during Disable Slot, code={}\n",
                        event.code
                    ));
                    continue;
                }
                match event.kind {
                    endpoint0::TRANSFER_EVENT => self.defer_transfer(event)?,
                    PORT_STATUS_CHANGE => {
                        ports.handle_port_event(io, event);
                    }
                    kind => report(format_args!(
                        "xhci-driver: ignoring event type {kind} during command\n"
                    )),
                }
            }
            // DOS-164: say which command, and whether its event sits in
            // the ring without an interrupt.
            let control = dma_read(command.wrapping_sub(self.dma).wrapping_add(12));
            let next = EVENT_RING + self.event.index * TRB_SIZE;
            let waiting = dma_read(next + 12) & 1 == self.event.cycle;
            report(format_args!(
                "xhci-driver: command type={} slot={} timed out\nxhci-driver: event waiting={waiting} USBSTS={:#010x}\n",
                (control >> 10) & 0x3f,
                control >> 24,
                io.regs.read(io.op + USBSTS),
            ));
            // Tell a lost interrupt from a command the controller never ran
            // and from a driver that was not scheduled in time.
            let late_ms = clock_get().map_or(0, |now| now.saturating_sub(end) / 1_000_000);
            let pending = io.irq.wait(Deadline::Now).unwrap_or(0);
            report(format_args!(
                "xhci-driver: timeout state IMAN={:#x} CRCR={:#x} TRB={:#010x} cycle={} irq_bits={pending:#x} late_ms={late_ms}\n",
                io.regs.read(io.intr + IMAN),
                io.regs.read(io.op + CRCR),
                control,
                self.command.cycle,
            ));
            self.abort_command(io)?;
            Err("MSI command completion timed out")
        }
    }
}
