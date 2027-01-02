// SPDX-License-Identifier: MIT OR Apache-2.0
//! User-space NVMe driver (ADR-0026, docs/STORAGE_DRIVERS.md "NVMe driver
//! plan").
//!
//! The kernel grants one `pci-device` capability for an NVMe controller,
//! after it has disabled the controller and turned bus mastering off. The
//! driver maps the registers and the first doorbells from BAR0, allocates
//! its queues, PRP list and bounce buffer through the DMA grant, and gives
//! the controller only the addresses the kernel returned. It uses the
//! admin queue and one I/O queue pair, one command in flight at a time
//! or several that are parts of one long request,
//! on the first active namespace. Completion is the controller's MSI-X (or
//! MSI) interrupt on vector 0; without one the driver polls. Every wait has
//! a timeout, and a fatal controller status fails the disk closed.
//!
//! Read-only first (ROADMAP 0.6): in `serve` mode the disk is reported
//! read-only and no Write or Flush command is ever sent. Only `selftest`
//! writes, and only to a namespace whose first block carries the test
//! marker. `selftest-abort` exits with the I/O queues live, so that the
//! kernel test can check that retirement disables the controller.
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
    use crate::layout::{
        self as l, Capabilities, Command, Controller, DATA, DATA_BYTES, DMA_PAGES, Namespace, PAGE,
    };
    use crate::pace::Pace;
    use core::fmt::{self, Write};
    use core::sync::atomic::{AtomicBool, Ordering};
    use libtoren::dma::fence;
    use libtoren::startup::Startup;
    use libtoren::{Deadline, Endpoint, Handle, Notification, clock_get, debug_write, hwlog};

    libtoren::entry!(run);

    const MMIO_VA: u64 = 0x3200_0000;
    const DMA_VA: u64 = 0x3400_0000;
    const COMMAND_TIMEOUT_NS: u64 = 5_000_000_000;
    /// A flush waits for all that the disk still has to write, which takes much longer than one
    /// request on a slow or busy disk (DOS-272). Shorter than what `part-server` waits (20 s).
    const FLUSH_TIMEOUT_NS: u64 = 15_000_000_000;
    /// How long an interrupt may trail its command's completion (MSI-X is
    /// posted), as in the AHCI driver (DOS-182).
    const LATE_IRQ_NS: u64 = 100_000_000;
    const IRQ_BIT: u64 = 1;
    const SECTOR_TEST_MARKER: &[u8] = b"TOREN-NVME-TEST";
    /// PCI class 01 (mass storage), 08 (NVM), prog-if 02 (NVM Express I/O).
    const CLASS: u32 = 0x01_08_02;

    #[derive(Clone, Copy)]
    struct Mmio {
        base: u64,
    }

    impl Mmio {
        fn address(&self, offset: u64) -> usize {
            assert!(offset.is_multiple_of(4) && offset + 4 <= l::MMIO_BYTES);
            (self.base + offset) as usize
        }
        fn read(&self, offset: u64) -> u32 {
            // SAFETY: an aligned register inside the mapped BAR0 pages.
            unsafe { core::ptr::without_provenance::<u32>(self.address(offset)).read_volatile() }
        }
        fn write(&self, offset: u64, value: u32) {
            // SAFETY: as in `read`.
            unsafe {
                core::ptr::without_provenance_mut::<u32>(self.address(offset)).write_volatile(value)
            }
        }
        /// A 64-bit register as two dword writes, low first.
        fn write64(&self, offset: u64, value: u64) {
            self.write(offset, value as u32);
            self.write(offset + 4, (value >> 32) as u32);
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

    fn dma_read<T>(offset: u64) -> T {
        // SAFETY: as in `dma_write`.
        unsafe { dma_ptr::<T>(offset).read_volatile() }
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

    /// A copy of one Identify page. Static, not on the 16 KiB stack; the
    /// driver has one thread.
    struct Scratch(core::cell::UnsafeCell<[u8; 4096]>);
    // SAFETY: used only by the driver's one thread, one borrow at a time.
    unsafe impl Sync for Scratch {}
    static SCRATCH: Scratch = Scratch(core::cell::UnsafeCell::new([0; 4096]));

    /// Copy the first page of the bounce buffer (Identify data) to `SCRATCH`
    /// and parse it.
    fn with_data_page<T>(parse: impl FnOnce(&[u8; 4096]) -> T) -> T {
        // SAFETY: one thread; the borrow ends before `with_data_page` returns
        // and no caller nests it.
        let page = unsafe { &mut *SCRATCH.0.get() };
        // SAFETY: the controller finished with the bounce buffer.
        unsafe { core::ptr::copy_nonoverlapping(dma_ptr::<u8>(DATA), page.as_mut_ptr(), 4096) };
        parse(page)
    }

    /// One submission/completion queue pair.
    struct Queue {
        id: u16,
        sq: u64,
        cq: u64,
        tail: u16,
        head: u16,
        phase: bool,
    }

    impl Queue {
        fn new(id: u16, sq: u64, cq: u64) -> Self {
            for offset in (0..PAGE).step_by(8) {
                dma_write::<u64>(sq + offset, 0);
                dma_write::<u64>(cq + offset, 0);
            }
            Queue {
                id,
                sq,
                cq,
                tail: 0,
                head: 0,
                phase: true,
            }
        }

        /// The next completion, once the controller has written it.
        fn entry(&self) -> Option<l::Completion> {
            let at = self.cq + u64::from(self.head) * l::CQ_ENTRY;
            l::poll_completion(self.phase, |offset| {
                let dword = dma_read::<u32>(at + offset);
                fence(Ordering::Acquire);
                dword
            })
        }
    }

    pub(crate) struct Disk {
        regs: Mmio,
        stride: u8,
        irq: Option<Notification>,
        admin: Queue,
        io: Queue,
        next_id: u16,
        requests: u64,
        interrupts: u64,
        /// The last command completed before its interrupt was seen.
        owed: bool,
        /// The last request was a read, and the disk could not read all of it.
        unreadable: bool,
        /// `LATE_IRQ_NS` in the self-test, which counts every interrupt; 0
        /// otherwise (see the AHCI driver).
        late_irq_ns: u64,
        dma: u64,
        ready_timeout_ns: u64,
        controller: Controller,
        namespace_id: u32,
        namespace: Namespace,
        /// Writes and flushes are refused (`selftest-abort`, and the
        /// self-test's own check of this). In `serve` and `install` the
        /// partition server decides what may be written, and the table
        /// fence in `disk-serve.rs` keeps the partition table out of reach
        /// outside the install boot.
        read_only: bool,
        failed: bool,
    }

    impl Disk {
        fn csts(&self) -> u32 {
            self.regs.read(l::CSTS)
        }

        /// [`Disk::issue`], and the hardware log's line about it. Reads and writes are far too
        /// many for the log, so of those only the slow and the failed ones get a line.
        fn submit(&mut self, io: bool, command: Command) -> Result<l::Completion, &'static str> {
            let start = now()?;
            libtoren::hwlog::refresh(start);
            let result = self.issue(io, command);
            if hwlog::is_on() {
                let us = now()?.saturating_sub(start) / 1000;
                if !io || us >= SLOW_US || result.is_err() {
                    hwlog!(
                        "{} command {:#04x} took {us} us: {}",
                        if io { "I/O" } else { "admin" },
                        command[0] as u8,
                        result.as_ref().err().unwrap_or(&"ok")
                    );
                }
            }
            result
        }

        /// Submit `command` on the admin or I/O queue and wait for its
        /// completion.
        fn issue(&mut self, io: bool, command: Command) -> Result<l::Completion, &'static str> {
            // The previous command's interrupt, if it trails its completion.
            self.collect_owed(Deadline::At(now()? + self.late_irq_ns));
            let id = self.post(io, command)?;
            let flush = io && command[0] as u8 == l::IO_FLUSH;
            let entry = self.completed(
                io,
                if flush {
                    FLUSH_TIMEOUT_NS
                } else {
                    COMMAND_TIMEOUT_NS
                },
            )?;
            if entry.id != id {
                self.failed = true;
                report(format_args!(
                    "nvme: completion for command {} (expected {id})\n",
                    entry.id
                ));
                return Err("completion does not match the command");
            }
            Ok(entry)
        }

        /// Give `command` to the controller. Returns its number.
        fn post(&mut self, io: bool, mut command: Command) -> Result<u16, &'static str> {
            if self.failed {
                return Err("controller failed");
            }
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            command[0] = (command[0] & 0xffff) | (u32::from(id) << 16);
            let queue = if io { &mut self.io } else { &mut self.admin };
            let slot = queue.sq + u64::from(queue.tail) * l::SQ_ENTRY;
            for (index, word) in command.iter().enumerate() {
                dma_write::<u32>(slot + 4 * index as u64, *word);
            }
            queue.tail = (queue.tail + 1) % l::QUEUE_ENTRIES;
            let (tail, queue_id) = (queue.tail, queue.id);
            // Command before the doorbell.
            fence(Ordering::SeqCst);
            self.regs
                .write(l::doorbell(self.stride, queue_id, false), u32::from(tail));
            self.requests += 1;
            Ok(id)
        }

        /// Wait for the next command to be completed, and take its completion. After an error the controller gets no more
        /// commands: others can still be under way, and use the buffer. Blocks that cannot be read or written are only the status of the
        /// completion.
        fn completed(&mut self, io: bool, timeout_ns: u64) -> Result<l::Completion, &'static str> {
            let deadline = now()? + timeout_ns;
            let mut interrupted = false;
            let mut pace = Pace::new();
            let entry = loop {
                let queue = if io { &self.io } else { &self.admin };
                if let Some(entry) = queue.entry() {
                    break entry;
                }
                let csts = self.csts();
                if csts == u32::MAX || csts & l::CSTS_CFS != 0 {
                    self.failed = true;
                    report(format_args!(
                        "nvme: controller fatal status CSTS={csts:#x}\n"
                    ));
                    return Err("controller fatal status");
                }
                match self.irq {
                    Some(irq) => match irq.wait(Deadline::At(deadline)) {
                        Ok(bits) if bits & IRQ_BIT != 0 => interrupted = true,
                        Ok(_) => {
                            self.failed = true;
                            return Err("unexpected notification");
                        }
                        Err(libtoren::Error::TimedOut) => {
                            self.failed = true;
                            return Err("command timed out");
                        }
                        Err(error) => {
                            self.failed = true;
                            report(format_args!("nvme: interrupt wait error {error:?}\n"));
                            return Err("interrupt wait failed");
                        }
                    },
                    None => {
                        if now()? >= deadline {
                            self.failed = true;
                            return Err("command timed out");
                        }
                        pace.pause();
                    }
                }
            };
            // The entry before the data it reports on.
            fence(Ordering::Acquire);
            if let Some(irq) = self.irq
                && !interrupted
            {
                // Completed before the first wait: consume its interrupt.
                interrupted = irq
                    .wait(Deadline::Now)
                    .is_ok_and(|bits| bits & IRQ_BIT != 0);
            }
            let queue = if io { &mut self.io } else { &mut self.admin };
            queue.head = (queue.head + 1) % l::QUEUE_ENTRIES;
            if queue.head == 0 {
                queue.phase = !queue.phase;
            }
            let (head, queue_id) = (queue.head, queue.id);
            self.regs
                .write(l::doorbell(self.stride, queue_id, true), u32::from(head));
            self.interrupts += u64::from(interrupted);
            self.owed = self.irq.is_some() && !interrupted;
            if entry.sq_id != queue_id {
                self.failed = true;
                report(format_args!(
                    "nvme: completion for queue {} on queue {queue_id}\n",
                    entry.sq_id
                ));
                return Err("completion does not match the command");
            }
            if entry.status != 0 {
                let answer = entry.status >> 8 == l::MEDIA_ERROR;
                self.failed |= io && !answer;
                report(format_args!(
                    "nvme: command {} on queue {queue_id} failed: status {:#x}\n",
                    entry.id, entry.status
                ));
                if !io || !answer {
                    return Err("controller reported an error");
                }
            }
            Ok(entry)
        }

        /// Count an interrupt that arrived after its command had completed.
        fn collect_owed(&mut self, deadline: Deadline) {
            if let Some(irq) = self.irq
                && self.owed
                && irq.wait(deadline).is_ok_and(|bits| bits & IRQ_BIT != 0)
            {
                self.interrupts += 1;
            }
            self.owed = false;
        }

        fn identify(&mut self, cns: u32, namespace: u32) -> Result<(), &'static str> {
            self.submit(false, l::identify(0, cns, namespace, self.dma + DATA))
                .map(|_| ())
        }

        /// The blocks that one command moves at most.
        fn command_sectors(&self) -> u64 {
            let limit = match self.controller.max_transfer {
                0 => l::COMMAND_BYTES,
                bytes => bytes.min(l::COMMAND_BYTES),
            };
            limit / self.namespace.block_size
        }

        /// The blocks that fit in the bounce buffer.
        fn max_sectors(&self) -> u64 {
            DATA_BYTES / self.namespace.block_size
        }

        /// Move `count` blocks between the bounce buffer and the disk, with as many commands at a time as it takes.
        fn transfer(&mut self, write: bool, sector: u64, count: u64) -> Result<(), &'static str> {
            if write && self.read_only {
                return Err("device is read-only");
            }
            l::check_request(self.namespace.blocks, sector, count)?;
            if count > self.max_sectors() {
                return Err("transfer larger than the bounce buffer");
            }
            let most = self.command_sectors();
            if count <= most {
                let command = self.piece(write, sector, 0, count, 0)?;
                let status = self.submit(true, command)?.status;
                return self.media(status != 0);
            }
            let start = now()?;
            libtoren::hwlog::refresh(start);
            self.collect_owed(Deadline::Now);
            // The number of the command that has each PRP list, while it is under way.
            let mut lists = [None; l::COMMANDS as usize];
            let mut posted = 0;
            let mut bad = false;
            loop {
                while posted < count
                    && !bad
                    && let Some(list) = lists.iter().position(Option::is_none)
                {
                    let part = (count - posted).min(most);
                    let command = self.piece(write, sector + posted, posted, part, list as u64)?;
                    lists[list] = Some(self.post(true, command)?);
                    posted += part;
                }
                if lists.iter().all(Option::is_none) {
                    break;
                }
                let entry = self.completed(true, COMMAND_TIMEOUT_NS)?;
                let Some(done) = lists.iter_mut().find(|id| **id == Some(entry.id)) else {
                    self.failed = true;
                    return Err("completion does not match a command");
                };
                *done = None;
                // The others under way still use the buffer.
                bad |= entry.status != 0;
            }
            // One interrupt can be for several of them, so nothing is known to be owed. One that comes later only
            // makes the next wait look once more.
            self.owed = false;
            let us = now()?.saturating_sub(start) / 1000;
            if hwlog::is_on() && us >= SLOW_US {
                hwlog!("I/O of {count} blocks took {us} us");
            }
            self.media(bad)
        }

        /// No command is under way, and the disk could not read or write some of the blocks if `bad`.
        fn media(&mut self, bad: bool) -> Result<(), &'static str> {
            self.unreadable = bad;
            if bad {
                Err("the disk reported bad blocks")
            } else {
                Ok(())
            }
        }

        /// The command that moves `count` blocks between `sector` and the block `at` of the bounce buffer, with its PRP list.
        fn piece(
            &self,
            write: bool,
            sector: u64,
            at: u64,
            count: u64,
            list: u64,
        ) -> Result<Command, &'static str> {
            let size = self.namespace.block_size;
            let data = self.dma + DATA + at * size;
            let list = l::PRP_LIST + list * l::PRP_LIST_BYTES;
            let (prp1, prp2, entries) =
                l::prps(data, self.dma + list, count * size).ok_or("transfer size")?;
            for index in 0..entries {
                dma_write::<u64>(list + 8 * index, data + (index + 1) * PAGE);
            }
            l::read_write(
                0,
                write,
                self.namespace_id,
                sector,
                count as u16,
                prp1,
                prp2,
            )
            .ok_or("transfer size")
        }

        fn whole_sectors(&self, bytes: usize) -> Result<u64, &'static str> {
            let bytes = bytes as u64;
            let size = self.namespace.block_size;
            if bytes == 0 || !bytes.is_multiple_of(size) || bytes / size > self.max_sectors() {
                return Err("buffer is not a whole number of sectors");
            }
            Ok(bytes / size)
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
            if self.read_only {
                return Err("device is read-only");
            }
            let count = self.whole_sectors(buffer.len())?;
            l::check_request(self.namespace.blocks, sector, count)?;
            // SAFETY: the controller owns no buffer between commands.
            unsafe {
                core::ptr::copy_nonoverlapping(buffer.as_ptr(), dma_ptr::<u8>(DATA), buffer.len())
            };
            self.transfer(true, sector, count)
        }

        fn flush_cache(&mut self) -> Result<(), &'static str> {
            if self.read_only {
                return Err("device is read-only");
            }
            let status = self.submit(true, l::flush(0, self.namespace_id))?.status;
            self.media(status != 0)
        }

        /// Disable the controller: deletes the queues and stops all DMA. A
        /// working controller gets a normal shutdown notification first, so
        /// it writes its cache and metadata to the media (Base 3.6.2).
        fn stop(&self) -> Result<(), &'static str> {
            if !self.failed {
                shutdown(self.regs, self.controller.shutdown_timeout_ns)?;
            }
            disable(self.regs, self.ready_timeout_ns)
        }
    }

    impl crate::serve::Disk for Disk {
        fn sector_size(&self) -> u64 {
            self.namespace.block_size
        }

        fn sectors(&self) -> u64 {
            self.namespace.blocks
        }

        fn is_read_only(&self) -> bool {
            self.read_only
        }

        fn can_flush(&self) -> bool {
            !self.read_only
        }

        fn auto_format(&self) -> bool {
            false
        }

        fn most(&self) -> u64 {
            crate::layout::DATA_BYTES
        }

        fn model(&self) -> &str {
            self.controller.model()
        }

        unsafe fn read_raw(
            &mut self,
            sector: u64,
            count: u64,
            to: *mut u8,
        ) -> Result<(), &'static str> {
            let size = self.namespace.block_size;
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
            if self.read_only {
                return Err("device is read-only");
            }
            let size = self.namespace.block_size;
            let mut done = 0;
            while done < count {
                let part = (count - done).min(self.max_sectors());
                let at = sector.checked_add(done).ok_or("request beyond disk end")?;
                l::check_request(self.namespace.blocks, at, part)?;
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
            // Without a volatile write cache a completed write is already
            // on the media: no command (as Linux).
            if !self.controller.write_cache && !self.read_only {
                return Ok(());
            }
            self.flush_cache()
        }

        fn goes_on(&mut self) -> bool {
            core::mem::take(&mut self.unreadable) && !self.failed
        }

        fn fail(&self) {
            let _ = self.stop();
        }
    }

    /// Normal shutdown notification on an enabled, ready controller; wait
    /// up to `timeout_ns` for `CSTS.SHST` to report it complete. A timeout
    /// is reported, and the disable that follows happens anyway.
    fn shutdown(regs: Mmio, timeout_ns: u64) -> Result<(), &'static str> {
        let (cc, csts) = (regs.read(l::CC), regs.read(l::CSTS));
        if cc & l::CC_EN == 0 || csts & (l::CSTS_RDY | l::CSTS_CFS) != l::CSTS_RDY {
            return Ok(());
        }
        regs.write(l::CC, (cc & !l::CC_SHN_MASK) | l::CC_SHN_NORMAL);
        let deadline = now()? + timeout_ns;
        let mut pace = Pace::new();
        loop {
            let csts = regs.read(l::CSTS);
            if csts == u32::MAX {
                return Err("controller does not respond");
            }
            if csts & l::CSTS_SHST_MASK == l::CSTS_SHST_DONE || csts & l::CSTS_CFS != 0 {
                return Ok(());
            }
            if now()? >= deadline {
                report(format_args!("nvme: shutdown did not complete in time\n"));
                return Ok(());
            }
            pace.pause();
        }
    }

    /// Clear `CC.EN` (and `CC.SHN`) and wait for `CSTS.RDY` to clear.
    fn disable(regs: Mmio, timeout_ns: u64) -> Result<(), &'static str> {
        let cc = regs.read(l::CC);
        if cc & l::CC_EN != 0 {
            regs.write(l::CC, cc & !(l::CC_EN | l::CC_SHN_MASK));
        }
        wait_ready(regs, false, timeout_ns)
    }

    /// Wait until `CSTS.RDY` is `ready`; a fatal status ends the wait early.
    fn wait_ready(regs: Mmio, ready: bool, timeout_ns: u64) -> Result<(), &'static str> {
        let deadline = now()? + timeout_ns;
        let mut pace = Pace::new();
        loop {
            let csts = regs.read(l::CSTS);
            if csts == u32::MAX {
                return Err("controller does not respond");
            }
            if (csts & l::CSTS_RDY != 0) == ready {
                return Ok(());
            }
            if ready && csts & l::CSTS_CFS != 0 {
                report(format_args!(
                    "nvme: controller fatal status CSTS={csts:#x} while enabling\n"
                ));
                return Err("controller fatal status");
            }
            if now()? >= deadline {
                return Err(if ready {
                    "controller did not become ready"
                } else {
                    "controller did not stop"
                });
            }
            pace.pause();
        }
    }

    fn run(start: Startup<'_>) -> u32 {
        libtoren::hwlog::refresh(0);
        match start
            .capability("pci-device")
            .ok_or("missing PCI capability")
            .and_then(|device| probe(device, start.args(), start.capability("disk")))
        {
            Ok(Mode::Selftest | Mode::Serve | Mode::Install) => 0,
            Ok(Mode::Abort) => ABORT_EXIT,
            Ok(Mode::List) => {
                report(format_args!("nvme: result: listed its disk\n"));
                LISTED_EXIT
            }
            Err(NO_NAMESPACE) => {
                report(format_args!("nvme: result: no active namespace\n"));
                NO_DISK_EXIT
            }
            Err(error) => {
                report(format_args!("nvme: result: FAIL {error}\n"));
                1
            }
        }
    }

    /// `selftest-abort` exits with this code while the I/O queues are live.
    const ABORT_EXIT: u32 = 3;
    /// No active namespace: the kernel then tries the next controller (as
    /// `ahci-driver` without an ATA disk).
    const NO_DISK_EXIT: u32 = 4;
    /// `list` named the controller's disk.
    const LISTED_EXIT: u32 = 5;
    const NO_NAMESPACE: &str = "no active namespace";

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Selftest,
        Abort,
        /// Serve the disk in sectors to the partition server (`../../disk-serve.rs`).
        Serve,
        /// `serve` in the kernel's install boot: the partition table may be written.
        Install,
        /// The hardware test: identify the controller and its first namespace,
        /// print model and size (serial hidden), create no I/O queue and end
        /// (DOS-217).
        List,
    }

    #[inline(never)]
    fn probe(device: Handle, args: &str, block: Option<Handle>) -> Result<Mode, &'static str> {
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
            _ => return Err("unknown mode"),
        };
        let block = match (mode, block) {
            (Mode::Serve | Mode::Install, None) => return Err("serve without a disk endpoint"),
            (Mode::Serve | Mode::Install, Some(block)) => Some(Endpoint(block)),
            _ => None,
        };
        let class = libtoren::pci_config_read(device, 8).map_err(|_| "PCI class")? >> 8;
        if class != CLASS {
            return Err("expected an NVMe controller");
        }
        // SAFETY: this process reserves the window for BAR0.
        unsafe { libtoren::pci_map_mmio(device, 0, 0, libtoren::window(MMIO_VA), l::MMIO_BYTES) }
            .map_err(|error| {
            report(format_args!("nvme: BAR0 mapping failed: {error:?}\n"));
            "BAR0 mapping denied (the kernel's PCI: line says why)"
        })?;
        let regs = Mmio {
            base: libtoren::window(MMIO_VA),
        };
        let (low, high) = (regs.read(l::CAP), regs.read(l::CAP + 4));
        if low == u32::MAX && high == u32::MAX {
            return Err("controller does not respond");
        }
        let cap: Capabilities = l::capabilities(low, high);
        let version = regs.read(l::VS);
        hwlog!(
            "start: mode {args}, CAP={high:08x}{low:08x} CC={:#010x} CSTS={:#x}",
            regs.read(l::CC),
            regs.read(l::CSTS)
        );
        if let Some(why) = cap.unusable() {
            report(format_args!("nvme: CAP={high:08x}{low:08x}: {why}\n"));
            return Err(why);
        }
        // The kernel disabled the controller before the grant; make sure.
        disable(regs, cap.ready_timeout_ns)?;
        // Bus mastering is off while DMA is allocated.
        // SAFETY: this range is reserved for DMA and published only below.
        let dma = unsafe {
            libtoren::pci_dma_alloc_map(device, libtoren::window(DMA_VA), DMA_PAGES * PAGE)
        }
        .map_err(|error| {
            report(format_args!("nvme: DMA allocation error {error:?}\n"));
            "DMA allocation"
        })?;
        let admin = Queue::new(l::ADMIN_QUEUE, l::ADMIN_SQ, l::ADMIN_CQ);
        let io = Queue::new(l::IO_QUEUE, l::IO_SQ, l::IO_CQ);
        let irq = bind_irq(device);
        libtoren::pci_enable_bus_master(device).map_err(|_| "bus master denied")?;
        regs.write(l::AQA, l::admin_queue_attributes());
        regs.write64(l::ASQ, dma + l::ADMIN_SQ);
        regs.write64(l::ACQ, dma + l::ADMIN_CQ);
        // Queue registers before the enable.
        fence(Ordering::SeqCst);
        regs.write(l::CC, l::controller_config() & !l::CC_EN);
        regs.write(l::CC, l::controller_config());
        let start = now()?;
        let ready = wait_ready(regs, true, cap.ready_timeout_ns);
        hwlog!(
            "controller enabled: {} after {} us, CSTS={:#x}",
            ready.err().unwrap_or("ready"),
            now()?.saturating_sub(start) / 1000,
            regs.read(l::CSTS)
        );
        ready?;
        report(format_args!(
            "nvme: controller version {}.{} queue entries={} timeout={} ms interrupts={}\n",
            version >> 16,
            (version >> 8) & 0xff,
            cap.max_entries,
            cap.ready_timeout_ns / 1_000_000,
            if irq.is_some() { "msi" } else { "polling" }
        ));

        let mut disk = Disk {
            regs,
            stride: cap.doorbell_stride,
            irq,
            admin,
            io,
            next_id: 1,
            requests: 0,
            interrupts: 0,
            owed: false,
            unreadable: false,
            late_irq_ns: if mode == Mode::Selftest {
                LATE_IRQ_NS
            } else {
                0
            },
            dma,
            ready_timeout_ns: cap.ready_timeout_ns,
            controller: Controller {
                serial: [b' '; 20],
                model: [b' '; 40],
                max_transfer: 0,
                write_cache: false,
                namespaces: 0,
                shutdown_timeout_ns: l::shutdown_timeout_ns(0),
            },
            namespace_id: 0,
            namespace: Namespace {
                blocks: 0,
                block_size: 512,
            },
            read_only: true,
            failed: false,
        };
        let result = open(&mut disk, cap, mode).and_then(|()| {
            if mode == Mode::Abort {
                let mut sector = [0u8; 512];
                let size = (disk.namespace.block_size as usize).min(512);
                disk.read(0, &mut sector[..size])?;
                report(format_args!("nvme: exiting with the queues live\n"));
                return Ok(());
            }
            if mode == Mode::List {
                return Ok(());
            }
            match block {
                Some(endpoint) => crate::serve::serve(
                    core::slice::from_mut(&mut disk),
                    endpoint,
                    "nvme",
                    crate::serve::Access::from_arg(args).unwrap_or(crate::serve::Access::Serve),
                ),
                None => selftest(&mut disk),
            }
        });
        if mode == Mode::Abort && result.is_ok() {
            return Ok(mode);
        }
        let stopped = disk.stop();
        result.and(stopped)?;
        if mode == Mode::Selftest {
            report(format_args!("nvme: controller disabled after test\n"));
        }
        Ok(mode)
    }

    /// Identify the controller and its first active namespace, create the
    /// I/O queue pair and (self-test modes) check the marker.
    fn open(disk: &mut Disk, cap: Capabilities, mode: Mode) -> Result<(), &'static str> {
        disk.identify(l::CNS_CONTROLLER, 0)?;
        disk.controller = with_data_page(|page| l::parse_controller(page, cap.min_page_shift));
        disk.identify(l::CNS_ACTIVE_NAMESPACES, 0)?;
        let active = with_data_page(l::active_namespaces).ok_or(NO_NAMESPACE)?;
        let namespace_id = active.first;
        if active.unused_count > 0 {
            let named = active.unused_count.min(l::NAMED_UNUSED);
            report(format_args!(
                "nvme: WARNING only namespace {namespace_id} is used; {} more not used: {:?}{}\n",
                active.unused_count,
                &active.unused[..named],
                if active.unused_count > named {
                    " and others"
                } else {
                    ""
                }
            ));
        }
        disk.identify(l::CNS_NAMESPACE, namespace_id)?;
        disk.namespace = with_data_page(l::parse_namespace)?;
        disk.namespace_id = namespace_id;
        let (c, n) = (&disk.controller, disk.namespace);
        // The installer will show exactly this before it may touch a disk.
        report(format_args!(
            "nvme: disk model=\"{}\" serial=\"{}\" namespace={namespace_id} blocks={} block={} size={} MiB cache={} max_transfer={} KiB\n",
            c.model(),
            shown_serial(c.serial()),
            n.blocks,
            n.block_size,
            n.blocks.saturating_mul(n.block_size) >> 20,
            if c.write_cache { "volatile" } else { "none" },
            disk.max_sectors() * n.block_size / 1024
        ));
        if mode == Mode::List {
            return Ok(());
        }
        disk.submit(false, l::set_queue_count(0))?;
        disk.submit(
            false,
            l::create_io_cq(0, l::IO_QUEUE, disk.dma + l::IO_CQ, disk.irq.is_some()),
        )?;
        disk.submit(
            false,
            l::create_io_sq(0, l::IO_QUEUE, disk.dma + l::IO_SQ, l::IO_QUEUE),
        )?;
        if mode == Mode::Selftest {
            let mut sector = [0u8; 512];
            if n.block_size != 512
                || disk.read(0, &mut sector).is_err()
                || !sector.starts_with(SECTOR_TEST_MARKER)
            {
                report(format_args!("nvme: no test marker; not touched\n"));
                return Err("no test disk");
            }
            disk.read_only = false;
        }
        if matches!(mode, Mode::Serve | Mode::Install) {
            disk.read_only = false;
        }
        Ok(())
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
                report(format_args!("nvme: no MSI or MSI-X ({error:?}); polling\n"));
                None
            }
        }
    }

    /// The QEMU test: the host puts the marker in block 0 and checks
    /// afterwards that the blocks written here reached the image file.
    fn selftest(disk: &mut Disk) -> Result<(), &'static str> {
        const RUN: u64 = 4;
        /// A 64 KiB transfer, which needs a PRP list.
        const LARGE_AT: u64 = 8;
        const LARGE: u64 = 128;
        /// Where the longest transfer goes.
        const LONG_AT: u64 = 512;
        report(format_args!("nvme: read block 0 OK (test marker)\n"));
        let mut run = [0u8; (RUN * 512) as usize];
        for (index, byte) in run.iter_mut().enumerate() {
            *byte = l::pattern(1 + index as u64 / 512, index % 512);
        }
        disk.write(1, &run)?;
        let mut back = [0u8; (RUN * 512) as usize];
        disk.read(1, &mut back)?;
        if back != run {
            return Err("blocks 1..=4 read back differently");
        }
        if disk.max_sectors() >= LARGE {
            // In the bounce buffer itself: 64 KiB does not fit on the stack.
            let expected = |index: u64| l::pattern(LARGE_AT + index / 512, (index % 512) as usize);
            for index in 0..LARGE * 512 {
                dma_write::<u8>(DATA + index, expected(index));
            }
            disk.transfer(true, LARGE_AT, LARGE)?;
            for index in 0..LARGE * 512 {
                dma_write::<u8>(DATA + index, 0);
            }
            disk.transfer(false, LARGE_AT, LARGE)?;
            if (0..LARGE * 512).any(|index| dma_read::<u8>(DATA + index) != expected(index)) {
                return Err("64 KiB transfer read back differently");
            }
            report(format_args!(
                "nvme: 64 KiB transfer through a PRP list OK\n"
            ));
        }
        let last = disk.namespace.blocks - 1;
        let mut sector = [0u8; 512];
        for (index, byte) in sector.iter_mut().enumerate() {
            *byte = l::pattern(last, index);
        }
        disk.write(last, &sector)?;
        let mut tail = [0u8; 512];
        disk.read(last, &mut tail)?;
        if tail != sector {
            return Err("last block read back differently");
        }
        disk.flush_cache()?;
        report(format_args!("nvme: write, read back and flush OK\n"));
        if disk.read(disk.namespace.blocks, &mut tail).is_ok() || disk.read(last, &mut run).is_ok()
        {
            return Err("request beyond the disk end was accepted");
        }
        report(format_args!("nvme: out-of-range requests refused\n"));
        // Read-only serving refuses writes before any command is sent.
        disk.read_only = true;
        let before = disk.requests;
        let refused =
            disk.write(1, &run).is_err() && disk.flush_cache().is_err() && disk.requests == before;
        disk.read_only = false;
        if !refused {
            return Err("read-only disk accepted a write");
        }
        report(format_args!("nvme: read-only refuses writes\n"));
        disk.collect_owed(Deadline::At(now()? + LATE_IRQ_NS));
        report(format_args!(
            "nvme: interrupts={} requests={}\n",
            disk.interrupts, disk.requests
        ));
        if disk.irq.is_some() && (disk.requests == 0 || disk.interrupts != disk.requests) {
            return Err("commands completed without their interrupt");
        }
        // Parts that are under way together: here one interrupt can be for several.
        let count = disk.max_sectors();
        let parts = count.div_ceil(disk.command_sectors());
        if LONG_AT + count <= disk.namespace.blocks && parts > 1 {
            let expected = |index: u64| l::pattern(LONG_AT + index / 512, (index % 512) as usize);
            for index in 0..count * 512 {
                dma_write::<u8>(DATA + index, expected(index));
            }
            let before = disk.requests;
            disk.transfer(true, LONG_AT, count)?;
            for index in 0..count * 512 {
                dma_write::<u8>(DATA + index, 0);
            }
            disk.transfer(false, LONG_AT, count)?;
            if (0..count * 512).any(|index| dma_read::<u8>(DATA + index) != expected(index))
                || disk.requests - before != 2 * parts
            {
                return Err("long transfer read back differently");
            }
            report(format_args!(
                "nvme: {} KiB transfer as {parts} commands at once OK\n",
                count / 2
            ));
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
