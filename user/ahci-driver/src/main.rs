// SPDX-License-Identifier: MIT OR Apache-2.0
//! User-space AHCI (SATA) driver (ADR-0026, docs/STORAGE_DRIVERS.md "AHCI
//! driver plan").
//!
//! The kernel grants one `pci-device` capability for an AHCI controller,
//! after it has taken the controller from the firmware (BIOS/OS handoff),
//! turned bus mastering off and reset the HBA. The driver maps the ABAR
//! through the capability, sets up the implemented ports, allocates its
//! command structures and bounce buffer through the DMA grant, and gives the
//! controller only the addresses the kernel returned. One command is in
//! flight at a time, on slot 0 of one port. Completion is the controller's
//! MSI (or MSI-X) interrupt, which the kernel routes to a notification; if
//! the controller has neither, the driver polls.
//!
//! Modes (the startup arguments): `serve` serves every ATA disk over the
//! endpoint `disk` (`../disk-serve.rs`), each to a client of its own, and
//! tells the kernel through the notification `found-disks` how many there are; it
//! never writes on its own. `selftest` and
//! `selftest-abort` are the QEMU driver tests and only write to a disk whose
//! first sector carries the test marker.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod layout;

#[cfg(target_os = "none")]
#[path = "../../disk-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod disk_protocol;

#[cfg(target_os = "none")]
#[path = "../../disk-serve.rs"]
mod serve;

#[cfg(any(test, target_os = "none"))]
#[path = "../../pace.rs"]
mod pace;

#[cfg(target_os = "none")]
mod target {
    use crate::layout::{self as l, Attached, DATA, DATA_BYTES, DMA_PAGES, Identity, PAGE};
    use crate::pace::Pace;
    use crate::serve::Disk as _;
    use core::fmt::{self, Write};
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use libtoren::dma::fence;
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Endpoint, Handle, Notification, clock_get, debug_write, hwlog};

    libtoren::entry!(run);

    /// The ABAR's first page (ports 0 to 29), or, for an ABAR smaller than
    /// a page, the page that holds it (DOS-176).
    const ABAR_VA: u64 = 0x3200_0000;
    const DMA_VA: u64 = 0x3400_0000;
    const REQUEST_TIMEOUT_NS: u64 = 5_000_000_000;
    /// A flush waits for all that the disk still has to write, which takes much longer than one
    /// request on a slow or busy disk (DOS-272). Shorter than what `part-server` waits (20 s).
    const FLUSH_TIMEOUT_NS: u64 = 15_000_000_000;
    /// How long an interrupt may trail its command's completion. MSI is
    /// posted: the command can show complete before the kernel has taken
    /// its interrupt (DOS-182).
    const LATE_IRQ_NS: u64 = 100_000_000;
    /// Port stop: `PxCMD.CR` and `FR` clear within 500 ms (AHCI 1.3.1, 10.1.2).
    const STOP_TIMEOUT_NS: u64 = 500_000_000;
    /// Link detection after the HBA reset, for all ports together. A port
    /// with no device at all (`DET` = 0) counts as empty after `EMPTY_NS`.
    const LINK_TIMEOUT_NS: u64 = 1_000_000_000;
    const EMPTY_NS: u64 = 200_000_000;
    /// A disk clears BSY after spin-up; hard disks can take seconds.
    const READY_TIMEOUT_NS: u64 = 10_000_000_000;
    const IRQ_BIT: u64 = 1;
    const SECTOR_TEST_MARKER: &[u8] = b"TOREN-AHCI-TEST";

    #[derive(Clone, Copy)]
    struct Mmio {
        base: u64,
        /// Bytes from `base` to the end of the mapped page.
        len: u64,
    }

    impl Mmio {
        fn address(&self, offset: u64) -> usize {
            assert!(offset.is_multiple_of(4) && offset + 4 <= self.len);
            (self.base + offset) as usize
        }
        fn read(&self, offset: u64) -> u32 {
            // SAFETY: an aligned register inside the mapped ABAR page.
            unsafe { core::ptr::without_provenance::<u32>(self.address(offset)).read_volatile() }
        }
        fn write(&self, offset: u64, value: u32) {
            // SAFETY: as in `read`.
            unsafe {
                core::ptr::without_provenance_mut::<u32>(self.address(offset)).write_volatile(value)
            }
        }
    }

    /// Shared DMA memory: accessed only through raw volatile pointers, never
    /// through Rust references, because the controller writes it.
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

    /// `readonly` (the hardware test boot) hides the disk's serial number: its log is meant to be
    /// shared publicly (docs/HWTEST.md).
    static HIDE_SERIAL: AtomicBool = AtomicBool::new(false);

    fn shown_serial(serial: &str) -> &str {
        if HIDE_SERIAL.load(Ordering::Relaxed) {
            "(hidden)"
        } else {
            serial
        }
    }

    /// A read or write that takes this long gets a line in the hardware log.
    const SLOW_US: u64 = 100_000;

    fn now() -> Result<u64, &'static str> {
        clock_get().map_err(|_| "clock")
    }

    /// Wait until `done` holds, yielding between checks.
    fn wait_for(timeout_ns: u64, mut done: impl FnMut() -> bool) -> Result<bool, &'static str> {
        let deadline = now()? + timeout_ns;
        let mut pace = Pace::new();
        loop {
            if done() {
                return Ok(true);
            }
            if now()? >= deadline {
                return Ok(false);
            }
            pace.pause();
        }
    }

    /// The port whose interrupts are on (its register block): the one that
    /// ran the last command. So one port never answers for another.
    static LISTENING: AtomicU32 = AtomicU32::new(0);

    #[derive(Clone, Copy)]
    pub(crate) struct Disk {
        abar: Mmio,
        /// The port's register block (offset in the ABAR) and number.
        port: u64,
        port_bit: u32,
        irq: Option<Notification>,
        requests: u64,
        interrupts: u64,
        /// The last command completed before its interrupt was seen.
        owed: bool,
        /// The last command got an error as the disk's answer.
        answered: bool,
        /// How long to wait for an owed interrupt before the next command:
        /// `LATE_IRQ_NS` in the selftest, which counts every interrupt, 0
        /// otherwise. The driver finds completions from the device's own
        /// state, so serving never needs to wait; a late bit there only
        /// causes one extra recheck in the next wait.
        late_irq_ns: u64,
        dma: u64,
        /// The disk's own page in the DMA allocation (its offset).
        page: u64,
        id: Identity,
    }

    impl Disk {
        /// The disk that would be on `port`, before it is identified.
        fn new(abar: Mmio, port: u32, dma: u64, irq: Option<Notification>, mode: Mode) -> Self {
            Disk {
                abar,
                port: l::port_base(port),
                port_bit: 1 << port,
                irq,
                requests: 0,
                interrupts: 0,
                owed: false,
                answered: false,
                late_irq_ns: if mode == Mode::Selftest {
                    LATE_IRQ_NS
                } else {
                    0
                },
                dma,
                page: 0,
                id: Identity {
                    model: [b' '; 40],
                    serial: [b' '; 20],
                    sectors: 0,
                    sector_size: 512,
                    physical_sector_size: 512,
                    flush_ext: false,
                },
            }
        }

        /// Let this port interrupt, and no other.
        fn listen(&self) {
            // Port registers are in the first page.
            let port = self.port as u32;
            let before = LISTENING.swap(port, Ordering::Relaxed);
            if self.irq.is_none() || before == port {
                return;
            }
            if before != 0 {
                self.abar.write(u64::from(before) + l::P_IE, 0);
            }
            self.clear_status();
            self.set(l::P_IE, l::IS_DONE | l::IS_ERRORS);
        }

        fn reg(&self, offset: u64) -> u32 {
            self.abar.read(self.port + offset)
        }
        fn set(&self, offset: u64, value: u32) {
            self.abar.write(self.port + offset, value)
        }

        /// Clear the port's and the controller's interrupt status for this
        /// port (port first, AHCI 1.3.1, 10.7.2.1).
        fn clear_status(&self) -> u32 {
            let status = self.reg(l::P_IS);
            self.set(l::P_IS, status);
            self.abar.write(l::IS, self.port_bit);
            status
        }

        /// [`Disk::issue`], and the hardware log's line about it. Reads and writes are far too
        /// many for the log, so of those only the slow and the failed ones get a line.
        fn command(
            &mut self,
            ata: u8,
            lba: u64,
            count: u16,
            bytes: u64,
            write: bool,
        ) -> Result<(), &'static str> {
            let start = now()?;
            libtoren::hwlog::refresh(start);
            let result = self.issue(ata, lba, count, bytes, write);
            if hwlog::is_on() {
                let us = now()?.saturating_sub(start) / 1000;
                let data = matches!(ata, l::ATA_READ_DMA_EXT | l::ATA_WRITE_DMA_EXT);
                if !data || us >= SLOW_US || result.is_err() {
                    hwlog!(
                        "port {}: command {ata:#04x} lba={lba} count={count} took {us} us: {}",
                        self.port_bit.trailing_zeros(),
                        result.err().unwrap_or("ok")
                    );
                }
            }
            result
        }

        /// Issue one command on slot 0 and wait for it. `bytes` of the bounce
        /// buffer are transferred (0: no data).
        fn issue(
            &mut self,
            ata: u8,
            lba: u64,
            count: u16,
            bytes: u64,
            write: bool,
        ) -> Result<(), &'static str> {
            if self.reg(l::P_CI) & 1 != 0 || self.reg(l::P_TFD) & (l::TFD_BSY | l::TFD_DRQ) != 0 {
                return Err("port busy before command");
            }
            let entries = if bytes == 0 { 0 } else { 1 };
            dma_write::<u32>(
                self.page + l::COMMAND_LIST,
                l::command_header(write, entries),
            );
            dma_write::<u32>(self.page + l::COMMAND_LIST + 4, 0);
            let table = self.dma + self.page + l::COMMAND_TABLE;
            dma_write::<u32>(self.page + l::COMMAND_LIST + 8, table as u32);
            dma_write::<u32>(self.page + l::COMMAND_LIST + 12, (table >> 32) as u32);
            let fis = l::h2d_fis(ata, lba, count);
            for (index, chunk) in fis.as_chunks::<4>().0.iter().enumerate() {
                let word = u32::from_le_bytes(*chunk);
                dma_write::<u32>(self.page + l::COMMAND_TABLE + 4 * index as u64, word);
            }
            if bytes != 0 {
                let data = self.dma + DATA;
                dma_write::<u32>(self.page + l::PRDT, data as u32);
                dma_write::<u32>(self.page + l::PRDT + 4, (data >> 32) as u32);
                dma_write::<u32>(self.page + l::PRDT + 8, 0);
                dma_write::<u32>(
                    self.page + l::PRDT + 12,
                    l::prd_count(bytes).ok_or("transfer size")?,
                );
            }
            // The previous command's interrupt, if it trails its completion.
            // The selftest waits for it before issuing: one notification bit
            // cannot tell two interrupts apart, so a late one landing during
            // this command's wait would be counted as this command's (DOS-182).
            self.collect_owed(Deadline::At(now()? + self.late_irq_ns));
            self.listen();
            self.clear_status();
            // Command structures before the issue register.
            fence(Ordering::SeqCst);
            self.set(l::P_CI, 1);

            let flush = matches!(ata, l::ATA_FLUSH_CACHE | l::ATA_FLUSH_CACHE_EXT);
            let deadline = now()?
                + if flush {
                    FLUSH_TIMEOUT_NS
                } else {
                    REQUEST_TIMEOUT_NS
                };
            let mut interrupted = false;
            let mut pace = Pace::new();
            while self.reg(l::P_CI) & 1 != 0 {
                if self.reg(l::P_IS) & l::IS_ERRORS != 0 {
                    break;
                }
                match self.irq {
                    Some(irq) => match irq.wait(Deadline::At(deadline)) {
                        Ok(bits) if bits & IRQ_BIT != 0 => interrupted = true,
                        Ok(_) => return Err("unexpected notification"),
                        Err(libtoren::Error::TimedOut) => return Err("command timed out"),
                        Err(error) => {
                            report(format_args!("ahci: interrupt wait error {error:?}\n"));
                            return Err("interrupt wait failed");
                        }
                    },
                    None => {
                        if now()? >= deadline {
                            return Err("command timed out");
                        }
                        pace.pause();
                    }
                }
            }
            if let Some(irq) = self.irq
                && !interrupted
            {
                // Completed before the first wait: consume its interrupt.
                interrupted = irq
                    .wait(Deadline::Now)
                    .is_ok_and(|bits| bits & IRQ_BIT != 0);
            }
            let status = self.clear_status();
            fence(Ordering::Acquire);
            self.requests += 1;
            self.interrupts += u64::from(interrupted);
            self.owed = self.irq.is_some() && !interrupted;
            let tfd = self.reg(l::P_TFD);
            if status & l::IS_ERRORS != 0 || tfd & l::TFD_ERR != 0 {
                report(format_args!(
                    "ahci: command {ata:#04x} failed: PxIS={status:#010x} PxTFD={tfd:#06x} PxSERR={:#010x}\n",
                    self.reg(l::P_SERR)
                ));
                // Only an error of the command itself, and nothing wrong on the way to the disk.
                self.answered = status & l::IS_ERRORS == l::IS_TASK_FILE && tfd & l::TFD_ICRC == 0;
                return Err("device reported an error");
            }
            if self.reg(l::P_CI) & 1 != 0 {
                return Err("command still issued");
            }
            Ok(())
        }

        /// Count an interrupt that arrived after its command had completed.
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

        /// Move up to `DATA_BYTES` between the bounce buffer and the disk.
        fn transfer(&mut self, write: bool, sector: u64, count: u64) -> Result<(), &'static str> {
            l::check_request(self.id.sectors, sector, count)?;
            let bytes = count
                .checked_mul(self.id.sector_size)
                .ok_or("transfer size")?;
            if bytes > DATA_BYTES {
                return Err("transfer larger than the bounce buffer");
            }
            let ata = if write {
                l::ATA_WRITE_DMA_EXT
            } else {
                l::ATA_READ_DMA_EXT
            };
            self.command(ata, sector, count as u16, bytes, write)
        }

        fn max_sectors(&self) -> u64 {
            DATA_BYTES / self.id.sector_size
        }

        fn read(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), &'static str> {
            let count = self.whole_sectors(buffer.len())?;
            self.transfer(false, sector, count)?;
            // SAFETY: the controller finished with the bounce buffer.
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
            let count = self.whole_sectors(buffer.len())?;
            l::check_request(self.id.sectors, sector, count)?;
            // SAFETY: the controller owns no buffer between commands.
            unsafe {
                core::ptr::copy_nonoverlapping(buffer.as_ptr(), dma_ptr::<u8>(DATA), buffer.len())
            };
            self.transfer(true, sector, count)
        }

        fn whole_sectors(&self, bytes: usize) -> Result<u64, &'static str> {
            let bytes = bytes as u64;
            let size = self.id.sector_size;
            if bytes == 0 || !bytes.is_multiple_of(size) || bytes / size > self.max_sectors() {
                return Err("buffer is not a whole number of sectors");
            }
            Ok(bytes / size)
        }

        /// Stop the port's command engine and FIS receive.
        fn stop(&self) -> Result<(), &'static str> {
            stop_port(self.abar, self.port)
        }
    }

    impl crate::serve::Disk for Disk {
        fn sector_size(&self) -> u64 {
            self.id.sector_size
        }

        fn sectors(&self) -> u64 {
            self.id.sectors
        }

        fn is_read_only(&self) -> bool {
            false
        }

        fn can_flush(&self) -> bool {
            true
        }

        fn auto_format(&self) -> bool {
            false
        }

        fn most(&self) -> u64 {
            crate::layout::MOST_BYTES
        }

        fn model(&self) -> &str {
            self.id.model()
        }

        unsafe fn read_raw(
            &mut self,
            sector: u64,
            count: u64,
            to: *mut u8,
        ) -> Result<(), &'static str> {
            let size = self.id.sector_size;
            let mut done = 0;
            while done < count {
                let part = (count - done).min(self.max_sectors());
                let at = sector.checked_add(done).ok_or("request beyond disk end")?;
                self.transfer(false, at, part)?;
                // SAFETY: the controller finished with the bounce buffer; the
                // caller guarantees the destination.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        dma_ptr::<u8>(DATA),
                        to.add((done * size) as usize),
                        (part * size) as usize,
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
            let size = self.id.sector_size;
            let mut done = 0;
            while done < count {
                let part = (count - done).min(self.max_sectors());
                let at = sector.checked_add(done).ok_or("request beyond disk end")?;
                l::check_request(self.id.sectors, at, part)?;
                // SAFETY: the controller owns no buffer between commands; the
                // caller guarantees the source.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        from.add((done * size) as usize),
                        dma_ptr::<u8>(DATA),
                        (part * size) as usize,
                    )
                };
                self.transfer(true, at, part)?;
                done += part;
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<(), &'static str> {
            let ata = if self.id.flush_ext {
                l::ATA_FLUSH_CACHE_EXT
            } else {
                l::ATA_FLUSH_CACHE
            };
            self.command(ata, 0, 0, 0, false)
        }

        /// As AHCI 1.3.1, 6.2.2.1, says after an error: the port is stopped, cleared and started again. Only the link could reset
        /// a disk that is busy then, and that one does not go on.
        fn goes_on(&mut self) -> bool {
            if !core::mem::take(&mut self.answered) {
                return false;
            }
            let command = self.reg(l::P_CMD);
            self.set(l::P_CMD, command & !l::CMD_ST);
            if wait_for(STOP_TIMEOUT_NS, || self.reg(l::P_CMD) & l::CMD_CR == 0) != Ok(true) {
                return false;
            }
            self.set(l::P_SERR, self.reg(l::P_SERR));
            self.clear_status();
            if self.reg(l::P_TFD) & (l::TFD_BSY | l::TFD_DRQ) != 0 {
                return false;
            }
            self.set(l::P_CMD, self.reg(l::P_CMD) | l::CMD_ST);
            true
        }

        fn fail(&self) {
            let _ = self.stop();
        }
    }

    fn stop_port(abar: Mmio, port: u64) -> Result<(), &'static str> {
        let cmd = abar.read(port + l::P_CMD);
        abar.write(port + l::P_CMD, cmd & !l::CMD_ST);
        if !wait_for(STOP_TIMEOUT_NS, || {
            abar.read(port + l::P_CMD) & l::CMD_CR == 0
        })? {
            return Err("port command engine did not stop");
        }
        let cmd = abar.read(port + l::P_CMD);
        abar.write(port + l::P_CMD, cmd & !l::CMD_FRE);
        if !wait_for(STOP_TIMEOUT_NS, || {
            abar.read(port + l::P_CMD) & l::CMD_FR == 0
        })? {
            return Err("port FIS receive did not stop");
        }
        Ok(())
    }

    fn run(start: Startup<'_>) -> u32 {
        libtoren::hwlog::refresh(0);
        match start
            .capability("pci-device")
            .ok_or(Failure::Error("missing PCI capability"))
            .and_then(|device| {
                probe(
                    device,
                    start.args(),
                    start.capability("disk"),
                    start.capability("found-disks").map(Notification),
                )
            }) {
            Ok(Mode::Selftest | Mode::Serve | Mode::Install) => 0,
            Ok(Mode::Abort) => ABORT_EXIT,
            Ok(Mode::List) => LISTED_EXIT,
            Err(Failure::NoDisk) => NO_DISK_EXIT,
            Err(Failure::Error(error)) => {
                report(format_args!("ahci: result: FAIL {error}\n"));
                1
            }
        }
    }

    /// `selftest-abort` exits with this code while a command list is live,
    /// so the kernel test can check that retirement resets the controller.
    const ABORT_EXIT: u32 = 3;
    /// `serve` found no ATA disk: the kernel then starts the file service
    /// without a disk.
    const NO_DISK_EXIT: u32 = 4;
    /// `list` named every ATA disk it found.
    const LISTED_EXIT: u32 = 5;
    /// ATA disks `list` identified.
    static LISTED: AtomicU32 = AtomicU32::new(0);

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Selftest,
        Abort,
        /// Serve the disk in sectors to the partition server (`../../disk-serve.rs`).
        Serve,
        /// `serve` in the kernel's install boot: the partition table may be written.
        Install,
        /// The hardware test: identify every ATA disk, print its model and size
        /// (serial hidden), read no sector and end (DOS-217).
        List,
    }

    enum Failure {
        NoDisk,
        Error(&'static str),
    }

    impl From<&'static str> for Failure {
        fn from(error: &'static str) -> Self {
            Failure::Error(error)
        }
    }

    #[inline(never)]
    fn probe(
        device: Handle,
        args: &str,
        block: Option<Handle>,
        count: Option<Notification>,
    ) -> Result<Mode, Failure> {
        let mode = match args {
            "selftest" => Mode::Selftest,
            "selftest-abort" => Mode::Abort,
            // `readonly`: the hardware test boot; served as `serve`, with writes refused.
            "serve" => Mode::Serve,
            "readonly" => {
                HIDE_SERIAL.store(true, Ordering::Relaxed);
                Mode::Serve
            }
            "install" => Mode::Install,
            "list" => {
                HIDE_SERIAL.store(true, Ordering::Relaxed);
                Mode::List
            }
            _ => return Err("unknown mode".into()),
        };
        let block = match (mode, block) {
            (Mode::Serve | Mode::Install, None) => {
                return Err("serve without a disk endpoint".into());
            }
            (Mode::Serve | Mode::Install, Some(block)) => Some(Endpoint(block)),
            _ => None,
        };
        let class = libtoren::pci_config_read(device, 8).map_err(|_| "PCI class")? >> 8;
        if class != 0x01_06_01 {
            return Err("expected an AHCI controller".into());
        }
        hwlog!("start: mode {args}");
        let bar5 = libtoren::pci_config_read(device, 0x24).map_err(|_| "PCI BAR5")?;
        let (offset, len) = l::abar_window(bar5);
        // SAFETY: this process reserves the window for the ABAR.
        unsafe { libtoren::pci_map_mmio(device, 5, 0, libtoren::window(ABAR_VA), PAGE) }.map_err(|error| {
            report(format_args!(
                "ahci: ABAR mapping failed: {error:?} (an ABAR under 4 KiB is granted only when nothing else shares its page)\n"
            ));
            "ABAR mapping denied (the kernel's PCI: line says why)"
        })?;
        let abar = Mmio {
            base: libtoren::window(ABAR_VA) + offset,
            len,
        };
        let cap = abar.read(l::CAP);
        if cap == u32::MAX {
            return Err("controller does not respond".into());
        }
        abar.write(l::GHC, l::GHC_AE);
        let pi = abar.read(l::PI);
        hwlog!("CAP={cap:#010x} PI={pi:#010x}");
        // Bus mastering is off while DMA is allocated.
        // SAFETY: this range is reserved for DMA and published only below.
        let dma = unsafe {
            libtoren::pci_dma_alloc_map(device, libtoren::window(DMA_VA), DMA_PAGES * PAGE)
        }
        .map_err(|error| {
            report(format_args!("ahci: DMA allocation error {error:?}\n"));
            "DMA allocation"
        })?;
        if cap & l::CAP_S64A == 0
            && dma
                .checked_add(DMA_PAGES * PAGE)
                .is_none_or(|end| end > 1 << 32)
        {
            return Err("DMA memory above 4 GiB for a 32-bit controller".into());
        }
        let irq = bind_irq(device);
        libtoren::pci_enable_bus_master(device).map_err(|_| "bus master denied")?;
        report(format_args!(
            "ahci: controller ports={} implemented={pi:#x} 64-bit={} interrupts={}\n",
            (cap & 0x1f) + 1,
            cap & l::CAP_S64A != 0,
            if irq.is_some() { "msi" } else { "polling" }
        ));

        // An empty one stands for "none".
        let mut disks = [Disk::new(abar, 0, dma, irq, mode); l::DISKS_MAX];
        let found = find_disks(abar, cap, pi, dma, irq, mode, &mut disks)?;
        let disks = &mut disks[..found];
        let listed = LISTED.load(Ordering::Relaxed);
        if mode == Mode::List && listed > 0 {
            report(format_args!(
                "ahci: result: listed {listed} ATA disk(s) (ports={} implemented={pi:#x})\n",
                (cap & 0x1f) + 1
            ));
            return Ok(mode);
        }
        // One summary line per controller, for real-hardware boot photos
        // (#308); the kernel's `Disk: AHCI` line names the controller.
        let Some(disk) = disks.first_mut() else {
            report(format_args!(
                "ahci: result: no ATA disk (ports={} implemented={pi:#x})\n",
                (cap & 0x1f) + 1
            ));
            return Err(Failure::NoDisk);
        };
        report(format_args!(
            "ahci: result: OK disks={found}, first: port {} model=\"{}\" size={} MiB ports={} interrupts={}\n",
            disk.port_bit.trailing_zeros(),
            disk.id.model(),
            disk.id.sectors.saturating_mul(disk.id.sector_size) >> 20,
            (cap & 0x1f) + 1,
            if irq.is_some() { "msi" } else { "polling" }
        ));
        if mode == Mode::Abort {
            let mut sector = [0u8; 512];
            disk.read(0, &mut sector[..disk.id.sector_size.min(512) as usize])?;
            report(format_args!("ahci: exiting with the port running\n"));
            return Ok(mode);
        }
        let result = match block {
            Some(endpoint) => {
                if let Some(count) = count {
                    // One bit for each disk.
                    count
                        .signal((1 << found) - 1)
                        .map_err(|_| "the kernel does not listen")?;
                }
                crate::serve::serve(
                    disks,
                    endpoint,
                    "ahci",
                    crate::serve::Access::from_arg(args).unwrap_or(crate::serve::Access::Serve),
                )
            }
            None => selftest(disk),
        };
        // Every port, also after one that does not stop.
        let stopped = disks.iter().map(Disk::stop).fold(Ok(()), Result::and);
        result.and(stopped)?;
        if mode == Mode::Selftest {
            report(format_args!("ahci: port stopped after test\n"));
        }
        Ok(mode)
    }

    fn bind_irq(device: Handle) -> Option<Notification> {
        let notify = Notification::create().ok()?;
        let irq = Notification(notify.handle());
        match libtoren::pci_irq_bind(device, irq, IRQ_BIT) {
            Ok(()) => {
                // The handle stays open for the life of the process.
                core::mem::forget(notify);
                Some(irq)
            }
            Err(error) => {
                report(format_args!("ahci: no MSI ({error:?}); polling\n"));
                None
            }
        }
    }

    /// Bring up every implemented port (10.1.2), wait for the links, and
    /// put the ATA disks in `disks` (in `selftest` modes: the first one whose
    /// sector 0 carries the test marker). Other ports are stopped again.
    /// Returns how many there are.
    fn find_disks(
        abar: Mmio,
        cap: u32,
        pi: u32,
        dma: u64,
        irq: Option<Notification>,
        mode: Mode,
        disks: &mut [Disk],
    ) -> Result<usize, &'static str> {
        let ports = || l::ports(cap, pi, abar.len);
        let mut started = 0u32;
        for port in ports() {
            let base = l::port_base(port);
            if stop_port(abar, base).is_err() {
                report(format_args!("ahci: port {port} does not stop; skipped\n"));
                continue;
            }
            abar.write(base + l::P_SERR, u32::MAX);
            abar.write(base + l::P_IS, u32::MAX);
            abar.write(base + l::P_IE, 0);
            let cmd = abar.read(base + l::P_CMD);
            let spin = if cap & l::CAP_SSS != 0 {
                l::CMD_SUD | l::CMD_POD
            } else {
                0
            };
            abar.write(base + l::P_CMD, cmd | spin);
            started |= 1 << port;
        }
        // Links come up in parallel after the HBA reset.
        let begin = now()?;
        wait_for(LINK_TIMEOUT_NS, || {
            let elapsed = now().unwrap_or(u64::MAX).saturating_sub(begin);
            ports()
                .filter(|port| started & (1 << port) != 0)
                .all(|port| {
                    let det = abar.read(l::port_base(port) + l::P_SSTS) & 0xf;
                    det == 3 || (det == 0 && elapsed >= EMPTY_NS) || det == 4
                })
        })?;
        let wanted = match mode {
            Mode::Serve | Mode::Install => disks.len(),
            Mode::Selftest | Mode::Abort | Mode::List => 1,
        };
        let mut found = 0;
        for port in ports().filter(|port| started & (1 << port) != 0) {
            let base = l::port_base(port);
            let ssts = abar.read(base + l::P_SSTS);
            hwlog!(
                "port {port}: PxSSTS={ssts:#x} PxTFD={:#x} PxSIG={:#010x} PxSERR={:#010x}",
                abar.read(base + l::P_TFD),
                abar.read(base + l::P_SIG),
                abar.read(base + l::P_SERR)
            );
            if ssts & 0xf != 3 {
                continue;
            }
            if found == wanted {
                report(format_args!(
                    "ahci: port {port}: not used: {found} disk(s) are in use already\n"
                ));
                continue;
            }
            // The page that the next disk keeps. A port that keeps none is
            // stopped below, before another one uses the page.
            let page = found as u64 * PAGE;
            let at = dma + page;
            abar.write(base + l::P_CLB, (at + l::COMMAND_LIST) as u32);
            abar.write(base + l::P_CLBU, ((at + l::COMMAND_LIST) >> 32) as u32);
            abar.write(base + l::P_FB, (at + l::RECEIVED_FIS) as u32);
            abar.write(base + l::P_FBU, ((at + l::RECEIVED_FIS) >> 32) as u32);
            // The device's first D2H FIS carries its signature.
            let cmd = abar.read(base + l::P_CMD);
            abar.write(base + l::P_CMD, cmd | l::CMD_FRE);
            let ready = wait_for(READY_TIMEOUT_NS, || {
                abar.read(base + l::P_TFD) & (l::TFD_BSY | l::TFD_DRQ) == 0
            })?;
            let kind = l::attached(ssts, abar.read(base + l::P_SIG));
            // `list` opens every ATA disk; `open_disk` keeps none of them.
            if ready && kind == Attached::Ata {
                let mut disk = Disk::new(abar, port, dma, irq, mode);
                disk.page = page;
                match open_disk(&mut disk, port, mode) {
                    Ok(true) => {
                        disks[found] = disk;
                        found += 1;
                        continue;
                    }
                    Ok(false) => {}
                    Err(error) => report(format_args!("ahci: port {port}: {error}\n")),
                }
            } else {
                let what = match kind {
                    Attached::Ata => "ATA device not ready",
                    Attached::Atapi => "ATAPI device (not supported)",
                    Attached::Other(_) => "port multiplier or bridge (not supported)",
                    Attached::Empty => "no device",
                };
                report(format_args!("ahci: port {port}: {what}\n"));
            }
            let _ = stop_port(abar, base);
        }
        Ok(found)
    }

    /// Start one port's command engine, identify the disk and (self-test
    /// modes) check the marker. `false`: not a disk for this mode.
    fn open_disk(disk: &mut Disk, port: u32, mode: Mode) -> Result<bool, &'static str> {
        let (abar, base) = (disk.abar, disk.port);
        abar.write(base + l::P_SERR, u32::MAX);
        let cmd = abar.read(base + l::P_CMD);
        abar.write(base + l::P_CMD, cmd | l::CMD_FRE | l::CMD_ST);
        disk.clear_status();
        if disk.irq.is_some() {
            abar.write(l::GHC, l::GHC_AE | l::GHC_IE);
        }
        disk.command(l::ATA_IDENTIFY, 0, 0, 512, false)?;
        let mut data = [0u8; 512];
        // SAFETY: the controller finished with the bounce buffer.
        unsafe { core::ptr::copy_nonoverlapping(dma_ptr::<u8>(DATA), data.as_mut_ptr(), 512) };
        disk.id = l::parse_identify(&data)?;
        let id = &disk.id;
        // The installer shows exactly this before it may touch a disk.
        report(format_args!(
            "ahci: port {port}: disk model=\"{}\" serial=\"{}\" sectors={} sector={} physical={} size={} MiB\n",
            id.model(),
            shown_serial(id.serial()),
            id.sectors,
            id.sector_size,
            id.physical_sector_size,
            id.sectors.saturating_mul(id.sector_size) >> 20
        ));
        if mode == Mode::List {
            LISTED.fetch_add(1, Ordering::Relaxed);
            return Ok(false);
        }
        if !matches!(mode, Mode::Serve | Mode::Install) {
            let mut sector = [0u8; 512];
            let size = (disk.id.sector_size as usize).min(512);
            if disk.id.sector_size != 512
                || disk.read(0, &mut sector[..size]).is_err()
                || !sector.starts_with(SECTOR_TEST_MARKER)
            {
                report(format_args!(
                    "ahci: port {port}: no test marker; not touched\n"
                ));
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The QEMU test: the host puts the marker in sector 0 and checks
    /// afterwards that the sectors written here reached the image file.
    fn selftest(disk: &mut Disk) -> Result<(), &'static str> {
        const RUN: u64 = 4;
        report(format_args!("ahci: read sector 0 OK (test marker)\n"));
        let mut run = [0u8; (RUN * 512) as usize];
        for (index, byte) in run.iter_mut().enumerate() {
            *byte = l::pattern(1 + index as u64 / 512, index % 512);
        }
        disk.write(1, &run)?;
        let mut back = [0u8; (RUN * 512) as usize];
        disk.read(1, &mut back)?;
        if back != run {
            return Err("sectors 1..=4 read back differently");
        }
        let last = disk.id.sectors - 1;
        let mut sector = [0u8; 512];
        for (index, byte) in sector.iter_mut().enumerate() {
            *byte = l::pattern(last, index);
        }
        disk.write(last, &sector)?;
        let mut tail = [0u8; 512];
        disk.read(last, &mut tail)?;
        if tail != sector {
            return Err("last sector read back differently");
        }
        disk.flush()?;
        report(format_args!("ahci: write, read back and flush OK\n"));
        if disk.read(disk.id.sectors, &mut tail).is_ok() || disk.read(last, &mut run).is_ok() {
            return Err("request beyond the disk end was accepted");
        }
        report(format_args!("ahci: out-of-range requests refused\n"));
        // Every command's interrupt must arrive, also when one comes after
        // the controller already showed the command complete (MSI is posted).
        disk.collect_owed(Deadline::At(now()? + LATE_IRQ_NS));
        report(format_args!(
            "ahci: interrupts={} requests={}\n",
            disk.interrupts, disk.requests
        ));
        if disk.irq.is_some() && (disk.requests == 0 || disk.interrupts != disk.requests) {
            return Err("commands completed without their interrupt");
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
