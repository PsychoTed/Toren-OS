// SPDX-License-Identifier: MIT OR Apache-2.0
//! User-space driver for memory cards in a standard SD host controller
//! (docs/STORAGE_DRIVERS.md "SD cards"): the slot of the Raspberry Pi 5, and card readers on PCI.
//!
//! The kernel grants one `pci-device` capability after it has reset the controller. The driver
//! identifies the card, turns on four data lines and high speed (50 MHz) where the card and the
//! controller have them, and moves up to 64 KiB per command through a bounce buffer with the
//! controller's own DMA (ADMA2). One command is in flight at a time. Its end is the controller's
//! interrupt; if the kernel has none for it, the driver polls. The signal voltage stays as it
//! is, so the faster modes that need 1.8 V are not used.
//!
//! Modes (the startup arguments) as in `ahci-driver`: `serve`, `readonly` and `install` serve the
//! card to one client over the endpoint `disk` and never write on their own; `list` names the
//! card. `selftest` and `selftest-abort` are the QEMU tests and only write to a card whose first
//! sector carries the test marker.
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
    use crate::layout::{self as l, Answer, Data, SECTOR};
    use crate::pace::Pace;
    use crate::serve::{Access, Disk as _};
    use core::fmt::{self, Write};
    use core::sync::atomic::Ordering;
    use libtoren::dma::fence;
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Endpoint, Handle, Notification, clock_get, debug_write, hwlog};

    libtoren::entry!(run);

    const REGISTERS_VA: u64 = 0x3200_0000;
    const DMA_VA: u64 = 0x3400_0000;
    const IRQ_BIT: u64 = 1;
    const MARKER: &[u8] = b"TOREN-SDHCI-TEST";
    /// A command without data, and one with (a card may take 500 ms to write a block).
    const COMMAND_NS: u64 = 1_000_000_000;
    const DATA_NS: u64 = 5_000_000_000;
    /// A card has a second to start (Physical Layer 4.2.3).
    const START_NS: u64 = 1_500_000_000;
    /// Tries of a read or write whose data arrived damaged.
    const TRIES: u32 = 3;
    /// A read or write that takes this long gets a line in the hardware log.
    const SLOW_US: u64 = 100_000;

    /// `selftest-abort` exits with this code while the card's clock runs, so that the kernel test
    /// can check that retirement resets the controller.
    const ABORT_EXIT: u32 = 3;
    /// No card in the slot, or none that this driver can use.
    const NO_DISK_EXIT: u32 = 4;
    /// `list` named the card.
    const LISTED_EXIT: u32 = 5;

    fn now() -> Result<u64, &'static str> {
        clock_get().map_err(|_| "clock")
    }

    /// Wait until `done` holds, yielding between checks.
    fn wait_for(timeout_ns: u64, mut done: impl FnMut() -> bool) -> Result<bool, &'static str> {
        let deadline = now()? + timeout_ns;
        let mut pace = Pace::new();
        while !done() {
            if now()? >= deadline {
                return Ok(false);
            }
            pace.pause();
        }
        Ok(true)
    }

    fn pause(ns: u64) -> Result<(), &'static str> {
        wait_for(ns, || false).map(|_| ())
    }

    /// The controller's registers, which each have a width of their own.
    #[derive(Clone, Copy)]
    struct Registers(u64);

    impl Registers {
        fn at<T>(self, offset: u64) -> *mut T {
            let size = core::mem::size_of::<T>() as u64;
            assert!(offset.is_multiple_of(size) && offset + size <= 0x100);
            core::ptr::without_provenance_mut((self.0 + offset) as usize)
        }
        fn read<T: Copy>(self, offset: u64) -> T {
            // SAFETY: an aligned register inside the mapped page.
            unsafe { self.at::<T>(offset).read_volatile() }
        }
        fn write<T: Copy>(self, offset: u64, value: T) {
            // SAFETY: as in `read`.
            unsafe { self.at::<T>(offset).write_volatile(value) }
        }
    }

    /// Shared DMA memory: accessed only through raw pointers, never through Rust references,
    /// because the controller writes it.
    fn dma_ptr<T>(offset: u64) -> *mut T {
        assert!(
            offset.is_multiple_of(core::mem::align_of::<T>() as u64)
                && offset + core::mem::size_of::<T>() as u64 <= l::DMA_PAGES * l::PAGE
        );
        core::ptr::without_provenance_mut::<T>((libtoren::window(DMA_VA) + offset) as usize)
    }

    /// Why a command failed.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fault {
        /// Nothing answered.
        Silent,
        /// The controller's error bits.
        Status(u32),
        /// The card's error bits.
        Card(u32),
        Other(&'static str),
    }

    impl From<&'static str> for Fault {
        fn from(error: &'static str) -> Self {
            Fault::Other(error)
        }
    }

    impl From<Fault> for &'static str {
        fn from(fault: Fault) -> Self {
            match fault {
                Fault::Silent => "the card does not answer",
                Fault::Status(_) => "the controller reported an error",
                Fault::Card(_) => "the card reported an error",
                Fault::Other(error) => error,
            }
        }
    }

    impl fmt::Display for Fault {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str((*self).into())?;
            match self {
                Fault::Status(bits) | Fault::Card(bits) => write!(f, " ({bits:#010x})"),
                _ => Ok(()),
            }
        }
    }

    struct Controller {
        registers: Registers,
        irq: Option<Notification>,
        dma: u64,
        /// The card's address, in the upper half as the commands want it.
        card: u32,
    }

    impl Controller {
        /// Issue one command and wait for its end. Returns the first response register.
        fn command(
            &self,
            index: u8,
            argument: u32,
            answer: Answer,
            data: Option<Data>,
        ) -> Result<u32, Fault> {
            let r = self.registers;
            let result = self.issue(index, argument, answer, data);
            r.write(l::SIGNAL_ON, 0u32);
            if result.is_err() {
                // Ends what is left of the command, so that the next one can start.
                r.write(l::RESET, l::RESET_COMMAND | l::RESET_DATA);
                let reset = l::RESET_COMMAND | l::RESET_DATA;
                if !wait_for(COMMAND_NS, || r.read::<u8>(l::RESET) & reset == 0)? {
                    return Err("the controller does not reset".into());
                }
            }
            result
        }

        fn issue(
            &self,
            index: u8,
            argument: u32,
            answer: Answer,
            data: Option<Data>,
        ) -> Result<u32, Fault> {
            let r = self.registers;
            let busy = if data.is_some() || answer == Answer::Busy {
                l::COMMAND_BUSY | l::DATA_BUSY
            } else {
                l::COMMAND_BUSY
            };
            if !wait_for(COMMAND_NS, || r.read::<u32>(l::PRESENT) & busy == 0)? {
                return Err("the controller is busy before a command".into());
            }
            let done = if busy & l::DATA_BUSY != 0 {
                l::TRANSFER_DONE
            } else {
                l::COMMAND_DONE
            };
            r.write(l::STATUS, r.read::<u32>(l::STATUS));
            if let Some(irq) = self.irq {
                // What an earlier command left. A late one only causes one more look below.
                let _ = irq.wait(Deadline::Now);
                r.write(l::SIGNAL_ON, done | l::ERRORS & !l::ERROR);
            }
            let mut mode = 0;
            if let Some(data) = data {
                let bytes = u64::from(data.block) * u64::from(data.blocks);
                let list = l::descriptors(self.dma + data.at, bytes).ok_or("transfer size")?;
                for (n, words) in (0u64..).zip(list) {
                    // SAFETY: inside the DMA memory, and the controller is idle.
                    unsafe { dma_ptr::<[u32; 2]>(l::DESCRIPTORS + 8 * n).write_volatile(words) };
                }
                r.write(l::DESCRIPTOR_ADDRESS, (self.dma + l::DESCRIPTORS) as u32);
                r.write(l::BLOCK_SIZE, data.block);
                r.write(l::BLOCK_COUNT, data.blocks);
                mode = l::transfer_mode(data);
            }
            r.write(l::ARGUMENT, argument);
            r.write(l::TRANSFER_MODE, mode);
            // The descriptors and the data before the command.
            fence(Ordering::SeqCst);
            r.write(l::COMMAND, l::command(index, answer, data.is_some()));

            let deadline = now()? + if data.is_some() { DATA_NS } else { COMMAND_NS };
            let mut pace = Pace::new();
            let status = loop {
                let status: u32 = r.read(l::STATUS);
                if status & (done | l::ERRORS) != 0 {
                    break status;
                }
                match self.irq {
                    Some(irq) => match irq.wait(Deadline::At(deadline)) {
                        Ok(_) => {}
                        Err(libtoren::Error::TimedOut) => return Err("command timed out".into()),
                        Err(_) => return Err("interrupt wait failed".into()),
                    },
                    None => {
                        if now()? >= deadline {
                            return Err("command timed out".into());
                        }
                        pace.pause();
                    }
                }
            };
            r.write(l::STATUS, status);
            fence(Ordering::Acquire);
            if status & l::NO_ANSWER != 0 {
                return Err(Fault::Silent);
            }
            if status & l::ERRORS != 0 {
                return Err(Fault::Status(status));
            }
            Ok(r.read(l::RESPONSE))
        }

        fn long(&self) -> [u32; 4] {
            core::array::from_fn(|n| self.registers.read(l::RESPONSE + 4 * n as u64))
        }

        /// One of the commands that follow command 55.
        fn application(
            &self,
            index: u8,
            argument: u32,
            answer: Answer,
            data: Option<Data>,
        ) -> Result<u32, Fault> {
            self.command(55, self.card, Answer::Short, None)?;
            self.command(index, argument, answer, data)
        }

        /// Wait until the card has finished what it was told.
        fn settle(&self) -> Result<(), Fault> {
            let deadline = now()? + DATA_NS;
            let mut pace = Pace::new();
            loop {
                let status = self.command(13, self.card, Answer::Short, None)?;
                if status & l::CARD_ERRORS != 0 {
                    return Err(Fault::Card(status));
                }
                if l::ready(status) {
                    return Ok(());
                }
                if now()? >= deadline {
                    return Err("the card stays busy".into());
                }
                pace.pause();
            }
        }

        fn clock(&self, base: u32, hz: u32, version: u16) -> Result<u32, &'static str> {
            let r = self.registers;
            let (bits, hz) = l::divider(base, hz, version);
            r.write(l::CLOCK, 0u16);
            r.write(l::CLOCK, bits | l::CLOCK_INTERNAL);
            if !wait_for(COMMAND_NS, || {
                r.read::<u16>(l::CLOCK) & l::CLOCK_STABLE != 0
            })? {
                return Err("the controller's clock does not start");
            }
            r.write(l::CLOCK, bits | l::CLOCK_INTERNAL | l::CLOCK_TO_CARD);
            Ok(hz)
        }

        fn stop(&self) {
            let r = self.registers;
            r.write(l::SIGNAL_ON, 0u32);
            r.write(l::CLOCK, 0u16);
        }
    }

    pub(crate) struct Disk {
        controller: Controller,
        size: l::Size,
        /// The card counts in bytes, not in sectors (up to 2 GB).
        bytes: bool,
        /// The card's or the slot's write protection.
        read_only: bool,
        name: l::Name,
    }

    impl Disk {
        /// Move up to `DATA_BYTES` between the bounce buffer and the card.
        fn transfer(&mut self, write: bool, sector: u64, count: u64) -> Result<(), &'static str> {
            l::check_request(self.size.sectors, sector, count)?;
            if count > l::DATA_BYTES / SECTOR {
                return Err("transfer larger than the bounce buffer");
            }
            if write && self.read_only {
                return Err("the card is write protected");
            }
            let argument = if self.bytes { sector * SECTOR } else { sector };
            let argument =
                u32::try_from(argument).map_err(|_| "request beyond the card's addresses")?;
            let index = match (write, count) {
                (false, 1) => 17,
                (false, _) => 18,
                (true, 1) => 24,
                (true, _) => 25,
            };
            let data = Data {
                at: l::DATA,
                block: SECTOR as u16,
                blocks: count as u16,
                write,
            };
            let start = now()?;
            hwlog::refresh(start);
            let c = &self.controller;
            let mut tries = 1;
            let result = loop {
                let result = c
                    .command(index, argument, Answer::Short, Some(data))
                    .and_then(|status| match status & l::CARD_ERRORS {
                        0 if write => c.settle(),
                        0 => Ok(()),
                        _ => Err(Fault::Card(status)),
                    });
                let Err(fault) = result else { break Ok(()) };
                report(format_args!(
                    "sdhci: command {index} at sector {sector} ({count} sectors), try {tries}: {fault}\n"
                ));
                if tries == TRIES {
                    break Err(fault.into());
                }
                tries += 1;
                // Out of the transfer, if the card is still in one. It refuses this otherwise.
                let _ = c.command(12, 0, Answer::Busy, None);
                if let Err(fault) = c.settle() {
                    break Err(fault.into());
                }
            };
            let us = now()?.saturating_sub(start) / 1000;
            if us >= SLOW_US || tries > 1 {
                hwlog!(
                    "command {index} at sector {sector} ({count} sectors) took {us} us, {tries} tries: {}",
                    result.err().unwrap_or("ok")
                );
            }
            result
        }

        /// One read or write of at most `DATA_BYTES`, for the self-test.
        fn read(&mut self, sector: u64, buffer: &mut [u8]) -> Result<(), &'static str> {
            let count = buffer.len() as u64 / SECTOR;
            // SAFETY: the buffer is that long.
            unsafe { self.read_raw(sector, count, buffer.as_mut_ptr()) }
        }

        fn write(&mut self, sector: u64, buffer: &[u8]) -> Result<(), &'static str> {
            let count = buffer.len() as u64 / SECTOR;
            // SAFETY: the buffer is that long.
            unsafe { self.write_raw(sector, count, buffer.as_ptr()) }
        }
    }

    impl crate::serve::Disk for Disk {
        fn sector_size(&self) -> u64 {
            SECTOR
        }

        fn sectors(&self) -> u64 {
            self.size.sectors
        }

        fn is_read_only(&self) -> bool {
            self.read_only
        }

        /// Every write waits until the card has stored it (`transfer`), and the card's optional
        /// cache stays off, so there is never anything left to do.
        fn can_flush(&self) -> bool {
            true
        }

        fn auto_format(&self) -> bool {
            false
        }

        fn most(&self) -> u64 {
            crate::layout::DATA_BYTES
        }

        fn model(&self) -> &str {
            self.name.text()
        }

        unsafe fn read_raw(
            &mut self,
            sector: u64,
            count: u64,
            to: *mut u8,
        ) -> Result<(), &'static str> {
            l::check_request(self.size.sectors, sector, count)?;
            let mut done = 0;
            while done < count {
                let part = (count - done).min(l::DATA_BYTES / SECTOR);
                self.transfer(false, sector + done, part)?;
                // SAFETY: the controller is done with the bounce buffer; the caller guarantees
                // the destination.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        dma_ptr::<u8>(l::DATA),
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
            l::check_request(self.size.sectors, sector, count)?;
            let mut done = 0;
            while done < count {
                let part = (count - done).min(l::DATA_BYTES / SECTOR);
                // SAFETY: the controller has no buffer between commands; the caller guarantees
                // the source.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        from.add((done * SECTOR) as usize),
                        dma_ptr::<u8>(l::DATA),
                        (part * SECTOR) as usize,
                    )
                };
                self.transfer(true, sector + done, part)?;
                done += part;
            }
            Ok(())
        }

        fn flush(&mut self) -> Result<(), &'static str> {
            self.controller.settle().map_err(Into::into)
        }

        fn fail(&self) {
            self.controller.stop();
        }
    }

    enum Failure {
        /// No card, for this reason.
        NoDisk(&'static str),
        Error(&'static str),
    }

    impl From<&'static str> for Failure {
        fn from(error: &'static str) -> Self {
            Failure::Error(error)
        }
    }

    impl From<Fault> for Failure {
        fn from(fault: Fault) -> Self {
            report(format_args!("sdhci: while the card started: {fault}\n"));
            Failure::Error(fault.into())
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Selftest,
        Abort,
        Serve(Access),
        List,
    }

    fn run(start: Startup<'_>) -> u32 {
        hwlog::refresh(0);
        let result = start
            .capability("pci-device")
            .ok_or(Failure::Error("missing PCI capability"))
            .and_then(|device| probe(device, start.args(), start.capability("disk")));
        match result {
            Ok(code) => code,
            Err(Failure::NoDisk(why)) => {
                report(format_args!("sdhci: result: no card ({why})\n"));
                NO_DISK_EXIT
            }
            Err(Failure::Error(error)) => {
                report(format_args!("sdhci: result: FAIL {error}\n"));
                1
            }
        }
    }

    #[inline(never)]
    fn probe(device: Handle, args: &str, endpoint: Option<Handle>) -> Result<u32, Failure> {
        let mode = match args {
            "selftest" => Mode::Selftest,
            "selftest-abort" => Mode::Abort,
            "list" => Mode::List,
            _ => Mode::Serve(Access::from_arg(args).ok_or("unknown mode")?),
        };
        // The hardware test's log is meant to be shared publicly (docs/HWTEST.md).
        let hide_serial = matches!(mode, Mode::List | Mode::Serve(Access::ReadOnly));
        let class = libtoren::pci_config_read(device, 8).map_err(|_| "PCI class")? >> 8;
        if class >> 8 != 0x0805 {
            return Err("expected an SD host controller".into());
        }
        hwlog!("start: mode {args}");
        let bar = libtoren::pci_config_read(device, 0x10).map_err(|_| "PCI BAR0")?;
        // SAFETY: this process reserves the window for the registers.
        unsafe { libtoren::pci_map_mmio(device, 0, 0, libtoren::window(REGISTERS_VA), l::PAGE) }
            .map_err(|_| "register mapping denied (the kernel's PCI: line says why)")?;
        let offset = l::register_offset(bar);
        if offset + 0x100 > l::PAGE {
            return Err("registers cross a page".into());
        }
        let r = Registers(libtoren::window(REGISTERS_VA) + offset);
        let capabilities: u32 = r.read(l::CAPABILITIES);
        let version: u16 = r.read(l::VERSION);
        if capabilities == u32::MAX {
            return Err("controller does not respond".into());
        }
        // Bus mastering is off while DMA is allocated.
        // SAFETY: this range is reserved for DMA and published only below.
        let dma = unsafe {
            libtoren::pci_dma_alloc_map(device, libtoren::window(DMA_VA), l::DMA_PAGES * l::PAGE)
        }
        .map_err(|_| "DMA allocation")?;
        let irq = bind_irq(device);
        libtoren::pci_enable_bus_master(device).map_err(|_| "bus master denied")?;
        report(format_args!(
            "sdhci: controller version {} capabilities={capabilities:#010x} present={:#010x} interrupts={}\n",
            (version & 0xff) + 1,
            r.read::<u32>(l::PRESENT),
            if irq.is_some() { "yes" } else { "polling" }
        ));
        if capabilities & l::CAP_ADMA2 == 0 {
            return Err("the controller has no ADMA2".into());
        }
        let controller = Controller {
            registers: r,
            irq,
            dma,
            card: 0,
        };
        let mut disk = start_card(controller, capabilities, version, hide_serial)?;
        match mode {
            Mode::List => {
                disk.controller.stop();
                return Ok(LISTED_EXIT);
            }
            Mode::Serve(access) => {
                let endpoint = Endpoint(endpoint.ok_or("serve without a disk endpoint")?);
                speed(&mut disk)?;
                let result = crate::serve::serve(
                    core::slice::from_mut(&mut disk),
                    endpoint,
                    "sdhci",
                    access,
                );
                disk.controller.stop();
                result?;
                return Ok(0);
            }
            Mode::Selftest | Mode::Abort => {}
        }
        let mut sector = [0u8; SECTOR as usize];
        disk.read(0, &mut sector)?;
        if !sector.starts_with(MARKER) {
            return Err("no test marker; not touched".into());
        }
        if mode == Mode::Abort {
            report(format_args!(
                "sdhci: exiting with the card's clock running\n"
            ));
            return Ok(ABORT_EXIT);
        }
        selftest(&mut disk)?;
        disk.controller.stop();
        Ok(0)
    }

    fn bind_irq(device: Handle) -> Option<Notification> {
        let notify = Notification::create().ok()?;
        let irq = Notification(notify.handle());
        libtoren::pci_irq_bind(device, irq, IRQ_BIT).ok()?;
        // The handle stays open for the life of the process.
        core::mem::forget(notify);
        Some(irq)
    }

    /// Power, clock, and the card's way to its transfer state (Physical Layer 4.2 and 4.3).
    #[inline(never)]
    fn start_card(
        mut c: Controller,
        capabilities: u32,
        version: u16,
        hide_serial: bool,
    ) -> Result<Disk, Failure> {
        let r = c.registers;
        let base =
            l::base_clock(capabilities, version).ok_or("the controller does not name its clock")?;
        let power = l::power(capabilities).ok_or("no 3.3 V for the card")?;
        // A card that another system switched to 1.8 V signals or a faster mode forgets that only
        // without power: 1 ms (Physical Layer 6.4.1), and the voltage needs time to fall.
        r.write(l::CLOCK, 0u16);
        r.write(l::POWER, 0u8);
        pause(10_000_000)?;
        r.write(l::POWER, power);
        r.write(l::TIMEOUT, 0xeu8);
        r.write(l::HOST_CONTROL, l::ADMA2);
        r.write(
            l::STATUS_ON,
            l::COMMAND_DONE | l::TRANSFER_DONE | l::ERRORS & !l::ERROR,
        );
        pause(10_000_000)?;
        c.clock(base, l::HZ_IDENTIFY, version)?;
        // At least 74 clocks before the first command.
        pause(1_000_000)?;

        c.command(0, 0, Answer::None, None)?;
        // Cards from before version 2 do not answer this.
        const CHECK: u32 = 0x1aa;
        let new = match c.command(8, CHECK, Answer::Short, None) {
            Ok(echo) if echo & 0xfff == CHECK => true,
            Ok(_) => return Err(Failure::NoDisk("the card does not take 3.3 V")),
            Err(Fault::Silent) => false,
            Err(fault) => return Err(fault.into()),
        };
        const LARGE: u32 = 1 << 30;
        const VOLTAGES: u32 = 0x00ff_8000;
        const READY: u32 = 1 << 31;
        let deadline = now()? + START_NS;
        let conditions = loop {
            let argument = VOLTAGES | if new { LARGE } else { 0 };
            match c.application(41, argument, Answer::Conditions, None) {
                Ok(conditions) if conditions & READY != 0 => break conditions,
                Ok(_) => {}
                Err(Fault::Silent) => return Err(Failure::NoDisk("nothing answers in the slot")),
                Err(fault) => return Err(fault.into()),
            }
            if now()? >= deadline {
                return Err(Failure::NoDisk("the card did not start"));
            }
            pause(10_000_000)?;
        };
        c.command(2, 0, Answer::Long, None)?;
        let name = l::name(&c.long());
        c.card = c.command(3, 0, Answer::Short, None)? & 0xffff_0000;
        c.command(9, c.card, Answer::Long, None)?;
        let size = l::size(&c.long())?;
        let mut hz = c.clock(base, l::HZ_DEFAULT, version)?;
        c.command(7, c.card, Answer::Busy, None)?;
        c.command(16, SECTOR as u32, Answer::Short, None)?;

        let answer = |block| Data {
            at: l::ANSWER,
            block,
            blocks: 1,
            write: false,
        };
        // SAFETY (both): the controller is done with this part of the DMA memory.
        let byte = |n: u64| unsafe { dma_ptr::<u8>(l::ANSWER + n).read_volatile() };
        c.application(51, 0, Answer::Short, Some(answer(8)))?;
        let (four, switch) = l::features(core::array::from_fn(|n| byte(n as u64)));
        let mut control = l::ADMA2;
        if four {
            c.application(6, 2, Answer::Short, None)?;
            control |= l::FOUR_BITS;
            r.write(l::HOST_CONTROL, control);
        }
        if switch && capabilities & l::CAP_HIGH_SPEED != 0 {
            c.command(6, l::SWITCH_HIGH_SPEED, Answer::Short, Some(answer(64)))?;
            if l::high_speed_chosen(byte(16)) {
                r.write(l::HOST_CONTROL, control | l::HIGH_SPEED);
                hz = c.clock(base, l::HZ_HIGH, version)?;
            }
        }
        c.settle()?;
        let read_only = size.read_only || r.read::<u32>(l::PRESENT) & l::WRITABLE == 0;
        // The installer shows exactly this before it may touch a disk.
        report(format_args!(
            "sdhci: disk model=\"{}\" serial=\"{}\" sectors={} sector={SECTOR} size={} MiB{}\n",
            name.text(),
            Serial((!hide_serial).then_some(name.serial)),
            size.sectors,
            size.sectors / 2048,
            if read_only { " write-protected" } else { "" }
        ));
        report(format_args!(
            "sdhci: {} data lines, {} kHz (from {} MHz)\n",
            if four { 4 } else { 1 },
            hz / 1000,
            base / 1_000_000
        ));
        Ok(Disk {
            controller: c,
            size,
            bytes: conditions & LARGE == 0,
            read_only,
            name,
        })
    }

    struct Serial(Option<u32>);

    impl fmt::Display for Serial {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.0 {
                Some(serial) => write!(f, "{serial:08x}"),
                None => f.write_str("(hidden)"),
            }
        }
    }

    /// How fast the card reads, for the boot log.
    fn speed(disk: &mut Disk) -> Result<(), &'static str> {
        const PART: u64 = l::DATA_BYTES / SECTOR;
        let parts = (disk.size.sectors / PART).min(16);
        let start = now()?;
        for n in 0..parts {
            disk.transfer(false, n * PART, PART)?;
        }
        let us = (now()? - start) / 1000;
        report(format_args!(
            "sdhci: read {} KiB in {us} us\n",
            parts * PART / 2
        ));
        Ok(())
    }

    /// The QEMU test: the host puts the marker in sector 0 and checks afterwards that the sectors
    /// written here reached the image file.
    fn selftest(disk: &mut Disk) -> Result<(), &'static str> {
        const RUN: usize = 4 * SECTOR as usize;
        report(format_args!("sdhci: read sector 0 OK (test marker)\n"));
        let sectors = disk.size.sectors;
        let mut run = [0u8; RUN];
        for (index, byte) in run.iter_mut().enumerate() {
            *byte = l::pattern(1 + (index / 512) as u64, index % 512);
        }
        let mut back = [0u8; RUN];
        disk.write(1, &run)?;
        disk.read(1, &mut back)?;
        if back != run {
            return Err("sectors 1..=4 read back differently");
        }
        // The whole bounce buffer, which takes two descriptors, from sector 8 on.
        const PART: u64 = l::DATA_BYTES / SECTOR;
        let fill = |mark: u8| {
            for index in 0..l::DATA_BYTES {
                let byte = l::pattern(8 + index / SECTOR, (index % SECTOR) as usize) ^ mark;
                // SAFETY: the controller has no buffer between commands.
                unsafe { dma_ptr::<u8>(l::DATA + index).write_volatile(byte) };
            }
        };
        fill(0);
        disk.transfer(true, 8, PART)?;
        fill(0xff);
        disk.transfer(false, 8, PART)?;
        for index in 0..l::DATA_BYTES {
            // SAFETY: as above.
            let byte = unsafe { dma_ptr::<u8>(l::DATA + index).read_volatile() };
            if byte != l::pattern(8 + index / SECTOR, (index % SECTOR) as usize) {
                return Err("64 KiB read back differently");
            }
        }
        let last = sectors - 1;
        let mut sector = [0u8; SECTOR as usize];
        for (index, byte) in sector.iter_mut().enumerate() {
            *byte = l::pattern(last, index);
        }
        disk.write(last, &sector)?;
        let mut tail = [0u8; SECTOR as usize];
        disk.read(last, &mut tail)?;
        if tail != sector {
            return Err("last sector read back differently");
        }
        disk.flush()?;
        report(format_args!("sdhci: write, read back and flush OK\n"));
        if disk.read(sectors, &mut tail).is_ok() || disk.read(last, &mut run).is_ok() {
            return Err("request beyond the disk end was accepted");
        }
        report(format_args!("sdhci: out-of-range requests refused\n"));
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
}
