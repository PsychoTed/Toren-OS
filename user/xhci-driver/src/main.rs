// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod target {
    use core::sync::atomic::{Ordering, fence};
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Handle, Notification, clock_get, debug_write, yield_now};

    libtoren::entry!(run);

    const PAGE: u64 = 4096;
    const BAR_VA: u64 = 0x3200_0000;
    const DMA_VA: u64 = 0x3300_0000;
    const MMIO_PAGES: u64 = 16;
    const DCBAA: u64 = 0;
    const COMMAND_RING: u64 = 64;
    const EVENT_RING: u64 = 512;
    const ERST: u64 = 1024;
    const EVENT_COUNT: u64 = 16;
    const IRQ_BIT: u64 = 1;

    const USBCMD: u64 = 0x00;
    const USBSTS: u64 = 0x04;
    const PAGESIZE: u64 = 0x08;
    const CRCR: u64 = 0x18;
    const DCBAAP: u64 = 0x30;
    const CONFIG: u64 = 0x38;
    const RUN: u32 = 1;
    const INTERRUPT_ENABLE: u32 = 1 << 2;
    const HALTED: u32 = 1;
    const CONTROLLER_ERROR: u32 = (1 << 2) | (1 << 12);
    const CONTROLLER_NOT_READY: u32 = 1 << 11;
    const EVENT_INTERRUPT: u32 = 1 << 3;

    const IMAN: u64 = 0;
    const IMOD: u64 = 4;
    const ERSTSZ: u64 = 8;
    const ERSTBA: u64 = 0x10;
    const ERDP: u64 = 0x18;
    const EVENT_HANDLER_BUSY: u64 = 1 << 3;

    const NO_OP_COMMAND: u32 = 23;
    const COMMAND_COMPLETION: u32 = 33;
    const PORT_STATUS_CHANGE: u32 = 34;
    const SUCCESS: u32 = 1;

    struct Registers {
        device: Handle,
        mapped: u16,
    }

    impl Registers {
        fn map_register(&mut self, offset: u64) -> Result<(), &'static str> {
            let page = offset / PAGE;
            if !offset.is_multiple_of(4) || page >= MMIO_PAGES {
                return Err("unsupported register offset");
            }
            if self.mapped & (1 << page) == 0 {
                // SAFETY: this process reserves this virtual window for BAR0.
                unsafe {
                    libtoren::pci_map_mmio(self.device, 0, page * PAGE, BAR_VA + page * PAGE, PAGE)
                }
                .map_err(|_| "BAR mapping denied")?;
                self.mapped |= 1 << page;
            }
            Ok(())
        }

        fn read(&self, offset: u64) -> u32 {
            assert!(offset.is_multiple_of(4) && offset / PAGE < MMIO_PAGES);
            assert!(self.mapped & (1 << (offset / PAGE)) != 0);
            // SAFETY: this aligned register is in a capability-mapped BAR page.
            unsafe {
                core::ptr::without_provenance::<u32>((BAR_VA + offset) as usize).read_volatile()
            }
        }

        fn write(&self, offset: u64, value: u32) {
            assert!(offset.is_multiple_of(4) && offset / PAGE < MMIO_PAGES);
            assert!(self.mapped & (1 << (offset / PAGE)) != 0);
            // SAFETY: this aligned register is in a writable BAR page.
            unsafe {
                core::ptr::without_provenance_mut::<u32>((BAR_VA + offset) as usize)
                    .write_volatile(value)
            };
        }

        fn write_pair(&self, offset: u64, value: u64) {
            self.write(offset, value as u32);
            self.write(offset + 4, (value >> 32) as u32);
        }
    }

    fn dma_write(offset: u64, value: u32) {
        assert!(offset.is_multiple_of(4) && offset < PAGE);
        // SAFETY: initialized once through a reserved, writable DMA page.
        unsafe {
            core::ptr::without_provenance_mut::<u32>((DMA_VA + offset) as usize)
                .write_volatile(value)
        };
    }

    fn dma_read(offset: u64) -> u32 {
        assert!(offset.is_multiple_of(4) && offset < PAGE);
        // SAFETY: aligned read of the shared DMA page. No references are formed.
        unsafe { core::ptr::without_provenance::<u32>((DMA_VA + offset) as usize).read_volatile() }
    }

    fn run(start: Startup<'_>) -> u32 {
        match start
            .capability("pci-device")
            .ok_or("missing PCI capability")
            .and_then(probe)
        {
            Ok(()) => {
                let _ = debug_write("xhci-driver: command completion via MSI OK\n");
                0
            }
            Err(error) => {
                let _ = debug_write("xhci-driver: FAIL ");
                let _ = debug_write(error);
                let _ = debug_write("\n");
                1
            }
        }
    }

    fn probe(device: Handle) -> Result<(), &'static str> {
        if libtoren::pci_config_read(device, 8).map_err(|_| "PCI class")? >> 8 != 0x0c0330 {
            return Err("expected xHCI");
        }
        let mut regs = Registers { device, mapped: 0 };
        regs.map_register(0)?;
        let op = u64::from(regs.read(0) & 0xff);
        let doorbell = u64::from(regs.read(0x14) & !3);
        let runtime = u64::from(regs.read(0x18) & !31);
        let intr = runtime + 0x20;
        if op < 0x20
            || !op.is_multiple_of(4)
            || doorbell < op + CONFIG + 4
            || runtime < op + CONFIG + 4
            || (runtime..intr + ERDP + 8).contains(&doorbell)
        {
            return Err("invalid controller layout");
        }
        for offset in [op + CONFIG, doorbell, intr + IMAN, intr + ERDP + 4] {
            regs.map_register(offset)?;
        }
        // This initial probe supports controllers without scratchpads.
        if regs.read(8) & 0xffe0_0000 != 0
            || regs.read(4) & 0xff == 0
            || regs.read(op + PAGESIZE) & 1 == 0
            || regs.read(op + USBSTS) & (HALTED | CONTROLLER_NOT_READY | CONTROLLER_ERROR) != HALTED
        {
            return Err("unsupported controller state");
        }

        // SAFETY: the process owns this fixed page and coordinates access via
        // ring cycle bits. No device addresses are used until initialization.
        let dma = unsafe { libtoren::pci_dma_alloc_map(device, DMA_VA, PAGE) }
            .map_err(|_| "DMA allocation")?;
        dma_write(ERST, (dma + EVENT_RING) as u32);
        dma_write(ERST + 4, ((dma + EVENT_RING) >> 32) as u32);
        dma_write(ERST + 8, EVENT_COUNT as u32);
        dma_write(COMMAND_RING + 12, (NO_OP_COMMAND << 10) | 1);
        fence(Ordering::SeqCst);

        // The controller can fetch the event segment table as soon as ERSTBA is set.
        let notify = Notification::create().map_err(|_| "notification")?;
        let irq = Notification(notify.handle());
        libtoren::pci_irq_bind(device, irq, IRQ_BIT).map_err(|_| "MSI binding")?;
        libtoren::pci_enable_bus_master(device).map_err(|_| "bus mastering")?;

        regs.write(op + CONFIG, 1);
        regs.write_pair(op + DCBAAP, dma + DCBAA);
        regs.write_pair(op + CRCR, (dma + COMMAND_RING) | 1);
        regs.write(intr + IMOD, 0);
        regs.write(intr + ERSTSZ, 1);
        regs.write_pair(intr + ERDP, dma + EVENT_RING);
        regs.write_pair(intr + ERSTBA, dma + ERST);

        regs.write(intr + IMAN, 2);
        regs.write(op + USBCMD, RUN | INTERRUPT_ENABLE);

        let end = clock_get()
            .map_err(|_| "clock")?
            .saturating_add(2_000_000_000);
        while regs.read(op + USBSTS) & HALTED != 0 {
            if clock_get().map_err(|_| "clock")? >= end {
                return Err("controller did not start");
            }
            yield_now().map_err(|_| "startup yield")?;
        }
        regs.write(doorbell, 0);
        completion(&regs, op, intr, irq, dma, end)
    }

    fn completion(
        regs: &Registers,
        op: u64,
        intr: u64,
        irq: Notification,
        dma: u64,
        end: u64,
    ) -> Result<(), &'static str> {
        let mut index = 0;
        loop {
            if irq.wait(Deadline::At(end)).map_err(|_| "MSI timeout")? & IRQ_BIT == 0 {
                return Err("unexpected notification");
            }
            if regs.read(op + USBSTS) & CONTROLLER_ERROR != 0 {
                return Err("controller error");
            }
            regs.write(op + USBSTS, EVENT_INTERRUPT);
            regs.write(intr + IMAN, 3);
            while index < EVENT_COUNT {
                let event = EVENT_RING + index * 16;
                let control = dma_read(event + 12);
                if control & 1 == 0 {
                    break;
                }
                fence(Ordering::Acquire);
                let kind = (control >> 10) & 0x3f;
                let command = u64::from(dma_read(event)) | (u64::from(dma_read(event + 4)) << 32);
                let valid = dma_read(event + 8) >> 24 == SUCCESS;
                index += 1;
                let next = dma + EVENT_RING + (index % EVENT_COUNT) * 16;
                regs.write_pair(intr + ERDP, next | EVENT_HANDLER_BUSY);
                match kind {
                    COMMAND_COMPLETION if valid && command == dma + COMMAND_RING => return Ok(()),
                    PORT_STATUS_CHANGE => {}
                    _ => return Err("unexpected xHCI event"),
                }
            }
            if index == EVENT_COUNT {
                return Err("event ring exhausted");
            }
        }
    }
}
