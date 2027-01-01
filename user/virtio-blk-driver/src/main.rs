// SPDX-License-Identifier: MIT OR Apache-2.0
//! User-space virtio-blk driver (modern PCI transport, ADR-0026).
//!
//! The kernel grants one `pci-device` capability. The driver maps the
//! virtio structures from the device's BARs, allocates its virtqueue and
//! bounce buffer through the DMA grant, and gives the device only the
//! addresses the kernel returned. One request is in flight at a time. The
//! request queue's completion interrupt is MSI-X vector 0, which the kernel
//! routes to a notification (DOS-168): the driver blocks on it, never polls.
//!
//! Modes (the startup arguments): `serve` serves the disk to one client over
//! the block service endpoint `block` (protocol 4, `../block-protocol.rs`);
//! `selftest` and `selftest-abort` are the QEMU driver tests.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
mod layout;

#[cfg(target_os = "none")]
#[path = "../../disk-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod disk_protocol;

#[cfg(target_os = "none")]
#[path = "../../disk-serve.rs"]
mod serve;

#[cfg(target_os = "none")]
mod target {
    use crate::layout::{
        self, AVAIL, DATA, DESCRIPTORS, DMA_PAGES, HEADER, MAX_SECTORS, PAGE, QUEUE_SIZE, Region,
        SECTOR, STATUS, USED,
    };
    use crate::serve::Disk as _;
    use core::fmt::{self, Write};
    use core::sync::atomic::Ordering;
    use libtoren::dma::fence;
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Endpoint, Handle, Notification, clock_get, debug_write, yield_now};

    libtoren::entry!(run);

    /// One 1 MiB virtual window per BAR slot.
    const BAR_VA: u64 = 0x3200_0000;
    const BAR_WINDOW: u64 = 0x10_0000;
    const DMA_VA: u64 = 0x3400_0000;
    const REQUEST_TIMEOUT_NS: u64 = 5_000_000_000;
    /// A flush waits for all that the disk still has to write, which takes much longer than one
    /// request on a slow or busy disk (DOS-272). Shorter than what `part-server` waits (20 s).
    const FLUSH_TIMEOUT_NS: u64 = 15_000_000_000;
    /// How long an interrupt may trail its request's completion. MSI-X is
    /// posted: the used index can move before the kernel has taken the
    /// interrupt (DOS-182).
    const LATE_IRQ_NS: u64 = 100_000_000;

    // Common configuration (virtio 1.2, 4.1.4.3).
    const DEVICE_FEATURE_SELECT: u64 = 0x00;
    const DEVICE_FEATURE: u64 = 0x04;
    const DRIVER_FEATURE_SELECT: u64 = 0x08;
    const DRIVER_FEATURE: u64 = 0x0c;
    const CONFIG_MSIX_VECTOR: u64 = 0x10;
    const NUM_QUEUES: u64 = 0x12;
    const DEVICE_STATUS: u64 = 0x14;
    const QUEUE_SELECT: u64 = 0x16;
    const QUEUE_SIZE_REG: u64 = 0x18;
    const QUEUE_MSIX_VECTOR: u64 = 0x1a;
    const QUEUE_ENABLE: u64 = 0x1c;
    const QUEUE_NOTIFY_OFF: u64 = 0x1e;
    const QUEUE_DESC: u64 = 0x20;
    const QUEUE_DRIVER: u64 = 0x28;
    const QUEUE_DEVICE: u64 = 0x30;
    const COMMON_LENGTH: u64 = 0x38;
    const NO_VECTOR: u16 = 0xffff;
    /// The request queue's MSI-X table entry, the one the kernel programs.
    const QUEUE_VECTOR: u16 = 0;
    /// Notification bit the kernel raises for the queue interrupt.
    const IRQ_BIT: u64 = 1;

    const ACKNOWLEDGE: u8 = 1;
    const DRIVER: u8 = 2;
    const DRIVER_OK: u8 = 4;
    const FEATURES_OK: u8 = 8;
    const NEEDS_RESET: u8 = 64;
    const FAILED: u8 = 128;

    const DESC_NEXT: u16 = 1;
    const DESC_WRITE: u16 = 2;

    const REQUEST_IN: u32 = 0;
    const REQUEST_OUT: u32 = 1;
    const REQUEST_FLUSH: u32 = 4;

    /// Capability-mapped BAR pages: one bit per page of each window.
    struct Bars {
        device: Handle,
        mapped: [u64; 6],
    }

    impl Bars {
        /// Map every page of `region[offset..offset + len]`.
        fn map(&mut self, region: Region, offset: u64, len: u64) -> Result<(), &'static str> {
            let start = region.offset.checked_add(offset).ok_or("register offset")?;
            let end = start.checked_add(len).ok_or("register offset")?;
            if offset
                .checked_add(len)
                .is_none_or(|end| end > region.length)
                || end > BAR_WINDOW
                || end > 64 * PAGE
            {
                return Err("virtio structure outside the BAR window");
            }
            let slot = usize::from(region.bar);
            for page in start / PAGE..end.div_ceil(PAGE) {
                if self.mapped[slot] & (1 << page) != 0 {
                    continue;
                }
                // SAFETY: this process reserves the window for this BAR slot.
                unsafe {
                    libtoren::pci_map_mmio(
                        self.device,
                        u64::from(region.bar),
                        page * PAGE,
                        window(region.bar) + page * PAGE,
                        PAGE,
                    )
                }
                .map_err(|error| {
                    report(format_args!(
                        "virtio-blk: BAR{} page {page:#x} mapping failed: {error:?}\n",
                        region.bar
                    ));
                    "BAR mapping denied"
                })?;
                self.mapped[slot] |= 1 << page;
            }
            Ok(())
        }
    }

    fn window(bar: u8) -> u64 {
        libtoren::window(BAR_VA) + u64::from(bar) * BAR_WINDOW
    }

    /// A mapped virtio structure. Every field is accessed with its natural
    /// width, as the transport requires; 64-bit fields as two dwords.
    #[derive(Clone, Copy)]
    struct Mmio {
        base: u64,
        length: u64,
    }

    impl Mmio {
        fn address(&self, offset: u64, width: u64) -> usize {
            assert!(offset.is_multiple_of(width) && offset + width <= self.length);
            (self.base + offset) as usize
        }
        fn read8(&self, offset: u64) -> u8 {
            // SAFETY: an aligned register inside a mapped BAR page.
            unsafe { core::ptr::without_provenance::<u8>(self.address(offset, 1)).read_volatile() }
        }
        fn write8(&self, offset: u64, value: u8) {
            // SAFETY: as in `read8`.
            unsafe {
                core::ptr::without_provenance_mut::<u8>(self.address(offset, 1))
                    .write_volatile(value)
            }
        }
        fn read16(&self, offset: u64) -> u16 {
            // SAFETY: as in `read8`.
            unsafe { core::ptr::without_provenance::<u16>(self.address(offset, 2)).read_volatile() }
        }
        fn write16(&self, offset: u64, value: u16) {
            // SAFETY: as in `read8`.
            unsafe {
                core::ptr::without_provenance_mut::<u16>(self.address(offset, 2))
                    .write_volatile(value)
            }
        }
        fn read32(&self, offset: u64) -> u32 {
            // SAFETY: as in `read8`.
            unsafe { core::ptr::without_provenance::<u32>(self.address(offset, 4)).read_volatile() }
        }
        fn write32(&self, offset: u64, value: u32) {
            // SAFETY: as in `read8`.
            unsafe {
                core::ptr::without_provenance_mut::<u32>(self.address(offset, 4))
                    .write_volatile(value)
            }
        }
        fn write64(&self, offset: u64, value: u64) {
            self.write32(offset, value as u32);
            self.write32(offset + 4, (value >> 32) as u32);
        }
    }

    fn structure(bars: &mut Bars, region: Region, length: u64) -> Result<Mmio, &'static str> {
        bars.map(region, 0, length)?;
        Ok(Mmio {
            base: window(region.bar) + region.offset,
            length,
        })
    }

    /// Shared DMA memory: accessed only through raw volatile pointers, never
    /// through Rust references, because the device writes it.
    fn dma_ptr<T>(offset: u64) -> *mut T {
        assert!(
            offset.is_multiple_of(core::mem::align_of::<T>() as u64)
                && offset + core::mem::size_of::<T>() as u64 <= DMA_PAGES * PAGE
        );
        core::ptr::without_provenance_mut::<T>((libtoren::window(DMA_VA) + offset) as usize)
    }

    fn dma_write<T>(offset: u64, value: T) {
        // SAFETY: an aligned location in the mapped DMA allocation.
        unsafe { dma_ptr::<T>(offset).write_volatile(value) }
    }

    fn dma_read<T>(offset: u64) -> T {
        // SAFETY: as in `dma_write`.
        unsafe { dma_ptr::<T>(offset).read_volatile() }
    }

    pub(crate) struct Disk {
        common: Mmio,
        notify: Mmio,
        notify_offset: u64,
        irq: Option<Notification>,
        /// Completed requests, and those whose interrupt was seen.
        requests: u64,
        interrupts: u64,
        /// The last request completed before its interrupt was seen.
        owed: bool,
        /// The last request was a read, and the disk could not read all of it.
        unreadable: bool,
        /// How long to wait for an owed interrupt before the next request:
        /// `LATE_IRQ_NS` in the selftest, which counts every interrupt, 0
        /// otherwise. The driver finds completions from the device's own
        /// state, so serving never needs to wait; a late bit there only
        /// causes one extra recheck in the next wait.
        late_irq_ns: u64,
        dma: u64,
        capacity: u64,
        features: u64,
        read_only: bool,
        avail: u16,
        used: u16,
    }

    impl crate::serve::Disk for Disk {
        fn sector_size(&self) -> u64 {
            SECTOR
        }

        fn sectors(&self) -> u64 {
            self.capacity
        }

        fn is_read_only(&self) -> bool {
            self.read_only
        }

        fn can_flush(&self) -> bool {
            self.features & layout::F_FLUSH != 0
        }

        fn auto_format(&self) -> bool {
            true
        }

        fn most(&self) -> u64 {
            crate::layout::DATA_BYTES
        }

        fn model(&self) -> &str {
            ""
        }

        /// Read in bounce-buffer-sized pieces. The memory is shared with the
        /// client, so it is only accessed through raw pointers.
        unsafe fn read_raw(
            &mut self,
            sector: u64,
            count: u64,
            to: *mut u8,
        ) -> Result<(), &'static str> {
            let mut done = 0;
            while done < count {
                let part = (count - done).min(MAX_SECTORS);
                let at = sector.checked_add(done).ok_or("request beyond disk end")?;
                layout::check_request(self.capacity, at, part)?;
                self.request(REQUEST_IN, at, part)?;
                // SAFETY: the device finished with the bounce buffer; the
                // caller guarantees the destination.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        dma_ptr::<u8>(DATA),
                        to.add((done * SECTOR) as usize),
                        (part * SECTOR) as usize,
                    )
                };
                done += part;
            }
            Ok(())
        }

        unsafe fn write_raw(
            &mut self,
            sector: u64,
            count: u64,
            from: *const u8,
        ) -> Result<(), &'static str> {
            if self.read_only {
                return Err("device is read-only");
            }
            let mut done = 0;
            while done < count {
                let part = (count - done).min(MAX_SECTORS);
                let at = sector.checked_add(done).ok_or("request beyond disk end")?;
                layout::check_request(self.capacity, at, part)?;
                // SAFETY: the device owns no buffer between requests; the
                // caller guarantees the source.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        from.add((done * SECTOR) as usize),
                        dma_ptr::<u8>(DATA),
                        (part * SECTOR) as usize,
                    )
                };
                self.request(REQUEST_OUT, at, part)?;
                done += part;
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<(), &'static str> {
            if self.features & layout::F_FLUSH == 0 {
                return Ok(());
            }
            self.request(REQUEST_FLUSH, 0, 0)
        }

        fn goes_on(&mut self) -> bool {
            core::mem::take(&mut self.unreadable)
        }

        fn fail(&self) {
            self.common.write8(DEVICE_STATUS, self.status() | FAILED);
        }
    }

    impl Disk {
        fn status(&self) -> u8 {
            self.common.read8(DEVICE_STATUS)
        }

        /// Count an interrupt that arrived after its request had completed.
        /// Waits until `deadline` at most; one that has not come by then is
        /// given up (left uncounted, so the selftest still sees it missing)
        /// and never waited for again.
        fn collect_owed(&mut self, deadline: Deadline) {
            if let Some(irq) = self.irq
                && self.owed
                && irq.wait(deadline).is_ok_and(|bits| bits & IRQ_BIT != 0)
            {
                self.interrupts += 1;
            }
            self.owed = false;
        }

        /// Reset and wait for `device_status` to read 0 (virtio 1.2, 2.4).
        pub(crate) fn reset(&self) -> Result<(), &'static str> {
            self.common.write8(DEVICE_STATUS, 0);
            let deadline = clock_get().map_err(|_| "clock")? + 100_000_000;
            while self.status() != 0 {
                if clock_get().map_err(|_| "clock")? >= deadline {
                    return Err("device reset timed out");
                }
                let _ = yield_now();
            }
            Ok(())
        }

        /// Submit one three-descriptor request and wait for its completion.
        fn request(&mut self, kind: u32, sector: u64, count: u64) -> Result<(), &'static str> {
            let bytes = count * SECTOR;
            let data_flags = if kind == REQUEST_IN { DESC_WRITE } else { 0 };
            dma_write::<u32>(HEADER, kind);
            dma_write::<u32>(HEADER + 4, 0);
            dma_write::<u64>(HEADER + 8, sector);
            dma_write::<u8>(STATUS, 0xff);
            let mut next = 0u16;
            let mut descriptor = |address: u64, length: u64, flags: u16| {
                let offset = DESCRIPTORS + 16 * u64::from(next);
                next += 1;
                let chained = if flags & DESC_NEXT != 0 { next } else { 0 };
                dma_write::<u64>(offset, self.dma + address);
                dma_write::<u32>(offset + 8, length as u32);
                dma_write::<u16>(offset + 12, flags);
                dma_write::<u16>(offset + 14, chained);
            };
            descriptor(HEADER, 16, DESC_NEXT);
            if kind != REQUEST_FLUSH {
                descriptor(DATA, bytes, DESC_NEXT | data_flags);
            }
            descriptor(STATUS, 1, DESC_WRITE);
            // The previous request's interrupt, if it trails its completion.
            // The selftest waits for it before notifying: one notification bit
            // cannot tell two interrupts apart, so a late one landing during
            // this request's wait would be counted as this request's (DOS-182).
            self.collect_owed(Deadline::At(
                clock_get().map_err(|_| "clock")? + self.late_irq_ns,
            ));
            let slot = u64::from(self.avail % QUEUE_SIZE);
            dma_write::<u16>(AVAIL + 4 + 2 * slot, 0);
            self.avail = self.avail.wrapping_add(1);
            // Descriptors and ring entry before the index; index before notify.
            fence(Ordering::Release);
            dma_write::<u16>(AVAIL + 2, self.avail);
            fence(Ordering::SeqCst);
            self.notify.write16(self.notify_offset, 0);

            // Block on the queue interrupt until the used index moves. A
            // bit left from an earlier request only causes one recheck.
            let irq = self.irq.ok_or("no queue interrupt")?;
            let limit = if kind == REQUEST_FLUSH {
                FLUSH_TIMEOUT_NS
            } else {
                REQUEST_TIMEOUT_NS
            };
            let deadline = clock_get().map_err(|_| "clock")? + limit;
            let mut interrupted = false;
            while dma_read::<u16>(USED + 2) == self.used {
                if self.status() & NEEDS_RESET != 0 {
                    return Err("device needs reset");
                }
                match irq.wait(Deadline::At(deadline)) {
                    Ok(bits) if bits & IRQ_BIT != 0 => interrupted = true,
                    Ok(_) => return Err("unexpected notification"),
                    Err(libtoren::Error::TimedOut) => return Err("request timed out"),
                    Err(error) => {
                        report(format_args!("virtio-blk: MSI-X wait error {error:?}\n"));
                        return Err("MSI-X wait failed");
                    }
                }
            }
            if !interrupted {
                // The device finished before the first wait. Consume its
                // interrupt now if it has arrived; otherwise it is owed.
                interrupted = irq
                    .wait(Deadline::Now)
                    .is_ok_and(|bits| bits & IRQ_BIT != 0);
            }
            self.requests += 1;
            self.interrupts += u64::from(interrupted);
            self.owed = !interrupted;
            fence(Ordering::Acquire);
            let slot = u64::from(self.used % QUEUE_SIZE);
            self.used = self.used.wrapping_add(1);
            if dma_read::<u16>(USED + 2) != self.used {
                return Err("device completed more requests than submitted");
            }
            if dma_read::<u32>(USED + 4 + 8 * slot) != 0 {
                return Err("completion for an unknown descriptor");
            }
            match dma_read::<u8>(STATUS) {
                0 => Ok(()),
                1 => {
                    self.unreadable = kind == REQUEST_IN;
                    Err("device reported I/O error")
                }
                2 => Err("device reported unsupported request"),
                _ => Err("invalid request status"),
            }
        }

        fn read(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), &'static str> {
            let count = sectors(buffer.len())?;
            layout::check_request(self.capacity, sector, count)?;
            self.request(REQUEST_IN, sector, count)?;
            // SAFETY: the device finished with the bounce buffer (the
            // acquire fence in `request`); the copy forms no reference to it.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    dma_ptr::<u8>(DATA),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                )
            };
            Ok(())
        }

        fn write(&mut self, sector: u64, buffer: &[u8]) -> Result<(), &'static str> {
            if self.read_only {
                return Err("device is read-only");
            }
            let count = sectors(buffer.len())?;
            layout::check_request(self.capacity, sector, count)?;
            // SAFETY: the device owns no buffer between requests.
            unsafe {
                core::ptr::copy_nonoverlapping(buffer.as_ptr(), dma_ptr::<u8>(DATA), buffer.len())
            };
            self.request(REQUEST_OUT, sector, count)
        }
    }

    fn sectors(bytes: usize) -> Result<u64, &'static str> {
        let bytes = bytes as u64;
        if bytes == 0 || !bytes.is_multiple_of(SECTOR) || bytes / SECTOR > MAX_SECTORS {
            return Err("buffer is not a whole number of sectors");
        }
        Ok(bytes / SECTOR)
    }

    fn run(start: Startup<'_>) -> u32 {
        match start
            .capability("pci-device")
            .ok_or("missing PCI capability")
            .and_then(|device| probe(device, start.args(), start.capability("disk")))
        {
            Ok(Mode::Selftest | Mode::Serve | Mode::Install) => 0,
            Ok(Mode::Abort) => ABORT_EXIT,
            Err(error) => {
                report(format_args!("virtio-blk: FAIL {error}\n"));
                1
            }
        }
    }

    /// `selftest-abort` exits with this code while the device is live, so
    /// the kernel test can check that retirement stops and resets it.
    const ABORT_EXIT: u32 = 3;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Selftest,
        Abort,
        /// Serve the disk in sectors to the partition server (`../../disk-serve.rs`).
        Serve,
        /// `serve` in the kernel's install boot: the partition table may be written.
        Install,
    }

    #[inline(never)]
    fn probe(device: Handle, args: &str, block: Option<Handle>) -> Result<Mode, &'static str> {
        let mode = match args {
            "selftest" => Mode::Selftest,
            "selftest-abort" => Mode::Abort,
            // `readonly`: the hardware test boot; served as `serve`, with writes refused.
            "serve" | "readonly" => Mode::Serve,
            "install" => Mode::Install,
            _ => return Err("unknown mode"),
        };
        let block = match (mode, block) {
            (Mode::Serve | Mode::Install, None) => return Err("serve without a disk endpoint"),
            (Mode::Serve | Mode::Install, Some(block)) => Some(Endpoint(block)),
            _ => None,
        };
        let id = libtoren::pci_config_read(device, 0).map_err(|_| "PCI identity")?;
        if id != 0x1042_1af4 {
            return Err("expected a modern virtio-blk function");
        }
        let found =
            layout::find_structures(|offset| libtoren::pci_config_read(device, offset).ok())?;
        let (common, notify, config) = match found {
            layout::Structures {
                common: Some(common),
                notify: Some(notify),
                device: Some(config),
            } => (common, notify, config),
            _ => return Err("missing virtio PCI structure"),
        };
        let mut bars = Bars {
            device,
            mapped: [0; 6],
        };
        let common = structure(&mut bars, common, COMMON_LENGTH)?;
        let config = structure(&mut bars, config, 8)?;
        let mut disk = Disk {
            common,
            notify: common,
            notify_offset: 0,
            irq: None,
            requests: 0,
            interrupts: 0,
            owed: false,
            unreadable: false,
            late_irq_ns: if mode == Mode::Selftest {
                LATE_IRQ_NS
            } else {
                0
            },
            dma: 0,
            capacity: 0,
            features: 0,
            read_only: false,
            avail: 0,
            used: 0,
        };
        if mode == Mode::Abort {
            start(&mut disk, &mut bars, notify, config)?;
            let mut sector = [0u8; SECTOR as usize];
            disk.read(0, &mut sector)?;
            report(format_args!("virtio-blk: exiting with the device live\n"));
            return Ok(mode);
        }
        let result = start(&mut disk, &mut bars, notify, config).and_then(|()| match block {
            Some(endpoint) => crate::serve::serve(
                core::slice::from_mut(&mut disk),
                endpoint,
                "virtio-blk",
                crate::serve::Access::from_arg(args).unwrap_or(crate::serve::Access::Serve),
            ),
            None => selftest(&mut disk),
        });
        if result.is_err() {
            disk.fail();
        }
        // Leave the device stopped; the kernel resets it again on exit.
        let stopped = disk.reset();
        result.and(stopped)?;
        if mode == Mode::Selftest {
            report(format_args!("virtio-blk: device reset after test\n"));
        }
        Ok(mode)
    }

    /// Initialization, virtio 1.2 section 3.1.1.
    fn start(
        disk: &mut Disk,
        bars: &mut Bars,
        (notify_region, multiplier): (Region, u32),
        config: Mmio,
    ) -> Result<(), &'static str> {
        let common = disk.common;
        disk.reset()?;
        common.write8(DEVICE_STATUS, ACKNOWLEDGE);
        common.write8(DEVICE_STATUS, ACKNOWLEDGE | DRIVER);
        let mut offered = 0u64;
        for half in 0..2u32 {
            common.write32(DEVICE_FEATURE_SELECT, half);
            offered |= u64::from(common.read32(DEVICE_FEATURE)) << (32 * half);
        }
        disk.features = layout::select_features(offered)?;
        disk.read_only = offered & layout::F_RO != 0;
        for half in 0..2u32 {
            common.write32(DRIVER_FEATURE_SELECT, half);
            common.write32(DRIVER_FEATURE, (disk.features >> (32 * half)) as u32);
        }
        common.write8(DEVICE_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK);
        if common.read8(DEVICE_STATUS) & FEATURES_OK == 0 {
            return Err("device refused the feature set");
        }
        if common.read16(NUM_QUEUES) == 0 {
            return Err("device has no queues");
        }
        common.write16(QUEUE_SELECT, 0);
        let max = common.read16(QUEUE_SIZE_REG);
        if max < QUEUE_SIZE || common.read16(QUEUE_ENABLE) != 0 {
            return Err("request queue unavailable");
        }
        // MSI-X must be enabled before vectors are assigned; config-change
        // events stay unmapped (virtio 1.2, 4.1.5.1.2).
        let notify = Notification::create().map_err(|_| "notification")?;
        let irq = Notification(notify.handle());
        libtoren::pci_irq_bind(device_of(bars), irq, IRQ_BIT).map_err(|error| {
            report(format_args!("virtio-blk: MSI-X binding error {error:?}\n"));
            "MSI-X binding"
        })?;
        // The handle stays open for the life of the process.
        core::mem::forget(notify);
        disk.irq = Some(irq);
        common.write16(CONFIG_MSIX_VECTOR, NO_VECTOR);
        common.write16(QUEUE_SIZE_REG, QUEUE_SIZE);
        common.write16(QUEUE_MSIX_VECTOR, QUEUE_VECTOR);
        if common.read16(QUEUE_MSIX_VECTOR) != QUEUE_VECTOR {
            return Err("device refused the queue MSI-X vector");
        }
        let notify_off = common.read16(QUEUE_NOTIFY_OFF);
        let offset = layout::notify_offset(notify_region, multiplier, notify_off)
            .ok_or("queue notify register outside its structure")?;
        bars.map(notify_region, offset - notify_region.offset, 2)?;
        disk.notify = Mmio {
            base: window(notify_region.bar),
            length: offset + 2,
        };
        disk.notify_offset = offset;

        // Bus mastering must be off while DMA is allocated.
        // SAFETY: this range is reserved for DMA and published only below.
        disk.dma = unsafe {
            libtoren::pci_dma_alloc_map(device_of(bars), libtoren::window(DMA_VA), DMA_PAGES * PAGE)
        }
        .map_err(|error| {
            report(format_args!("virtio-blk: DMA allocation error {error:?}\n"));
            "DMA allocation"
        })?;
        common.write64(QUEUE_DESC, disk.dma + DESCRIPTORS);
        common.write64(QUEUE_DRIVER, disk.dma + AVAIL);
        common.write64(QUEUE_DEVICE, disk.dma + USED);
        common.write16(QUEUE_ENABLE, 1);
        libtoren::pci_enable_bus_master(device_of(bars)).map_err(|_| "bus master denied")?;
        common.write8(
            DEVICE_STATUS,
            ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK,
        );
        if common.read8(DEVICE_STATUS) & (FAILED | NEEDS_RESET) != 0 {
            return Err("device failed after DRIVER_OK");
        }
        let low = u64::from(config.read32(0));
        let high = u64::from(config.read32(4));
        disk.capacity = low | (high << 32);
        report(format_args!(
            "virtio-blk: ready capacity={} sectors features={:#x} read_only={}\n",
            disk.capacity, disk.features, disk.read_only
        ));
        if disk.capacity == 0 {
            return Err("disk is empty");
        }
        Ok(())
    }

    fn device_of(bars: &Bars) -> Handle {
        bars.device
    }

    /// The QEMU test: the host fills sector 0 with a marker and checks
    /// afterwards that the sectors written here reached the image file.
    fn selftest(disk: &mut Disk) -> Result<(), &'static str> {
        const MARKER: &[u8] = b"TOREN-VIRTIO-BLK-TEST";
        const RUN: u64 = 4;
        let mut sector = [0u8; SECTOR as usize];
        disk.read(0, &mut sector)?;
        if !sector.starts_with(MARKER) {
            return Err("sector 0 lacks the test marker");
        }
        report(format_args!("virtio-blk: read sector 0 OK\n"));

        let mut run = [0u8; (RUN * SECTOR) as usize];
        for (index, byte) in run.iter_mut().enumerate() {
            *byte = layout::pattern(1 + index as u64 / SECTOR, index % SECTOR as usize);
        }
        disk.write(1, &run)?;
        let mut back = [0u8; (RUN * SECTOR) as usize];
        disk.read(1, &mut back)?;
        if back != run {
            return Err("sectors 1..=4 read back differently");
        }
        let last = disk.capacity - 1;
        for (index, byte) in sector.iter_mut().enumerate() {
            *byte = layout::pattern(last, index);
        }
        disk.write(last, &sector)?;
        let mut tail = [0u8; SECTOR as usize];
        disk.read(last, &mut tail)?;
        if tail != sector {
            return Err("last sector read back differently");
        }
        disk.flush()?;
        report(format_args!("virtio-blk: write and read back OK\n"));

        if disk.read(disk.capacity, &mut tail).is_ok() || disk.read(last, &mut run).is_ok() {
            return Err("request beyond the disk end was accepted");
        }
        report(format_args!("virtio-blk: out-of-range requests refused\n"));
        // Every request must have completed with its interrupt: proof that
        // MSI-X delivery works and the driver waits on it (DOS-168). The
        // last request's interrupt may still trail its completion.
        disk.collect_owed(Deadline::At(
            clock_get().map_err(|_| "clock")? + LATE_IRQ_NS,
        ));
        report(format_args!(
            "virtio-blk: interrupts={} requests={}\n",
            disk.interrupts, disk.requests
        ));
        if disk.requests == 0 || disk.interrupts != disk.requests {
            return Err("requests completed without their interrupt");
        }
        Ok(())
    }

    /// One console write per message.
    pub(crate) fn report(args: fmt::Arguments<'_>) {
        struct Line {
            bytes: [u8; 192],
            len: usize,
        }
        impl Write for Line {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                let room = self.bytes.len() - self.len;
                let take = text.len().min(room);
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
        let end = (0..=line.len)
            .rev()
            .find(|&end| core::str::from_utf8(&line.bytes[..end]).is_ok())
            .unwrap_or(0);
        if let Ok(text) = core::str::from_utf8(&line.bytes[..end]) {
            let _ = debug_write(text);
        }
    }
}
