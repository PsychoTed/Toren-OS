// SPDX-License-Identifier: MIT OR Apache-2.0
//! The partition server (DOS-180, docs/STORAGE_DRIVERS.md "Partition layer"): the one client
//! of a block driver's raw disk service (`../../disk-protocol.rs`), and the server of the
//! disk's partitions to the file system servers (`../../block-protocol.rs`).
//!
//! It parses the partition table (`../../gpt.rs`), which is untrusted on-disk data, in a
//! process without a DMA grant: a parser bug here can lose or corrupt data on this disk, but
//! cannot reach memory through the device. The block driver no longer reads any block
//! contents.
//!
//! The kernel starts it after the driver serves (`kernel/src/fs.rs`), with:
//! * `disk`: SEND and GRANT on the driver's endpoint (to pass windows on);
//! * `block`: RECEIVE, the Toren partition for `tfs-server` (or the whole disk for the
//!   installer, in install mode, or the partitions of an installed disk, in update mode);
//! * `block-ro`: RECEIVE, the other partitions, read-only, for `fsread` (only in
//!   `serve` mode);
//! * `block-fat`: RECEIVE, one FAT or exFAT partition at a time, read and write (never the EFI
//!   system partition, Toren's, NTFS or ext; only in `serve` mode);
//! * `block-slot`: RECEIVE, the system slot that is not running, for `updater` (only in `serve`
//!   mode, with `boot=`);
//! * `block-conf`: RECEIVE, some of the settings in `toren/boot.conf`, for `settings-server` (only in `serve` mode, with
//!   `boot=`);
//! * `block-manage`: RECEIVE, single partitions of the disk that Toren runs from, for the disk manager's engine (only in
//!   `serve` mode, ADR-0078);
//! * `block-swap`: RECEIVE, the swap partition, for `swap-service` (only in `serve` mode, ADR-0039);
//! * `found`: SEND, the notification with which this server says what is on the disk, before it
//!   serves (`serve::FOUND_LOOKED` and the others; not in the installer's boots). The kernel starts
//!   one server for each disk until it has found the one to use, and lets go of the others;
//! * `boot`: RECEIVE and SEND, the notification with which the kernel says that the shell or
//!   desktop has run for a while (`serve::BOOT_WORKS`; only in `serve` mode, with `boot=`).
//!
//! Its argument is `serve`, followed by ` boot=<GUID>` when the kernel was read from a GPT
//! partition (32 hexadecimal digits, in the order of the table's bytes), or, only in the "Install Toren OS" boot, `install`, or, only in the
//! "Update Toren OS" boot, `update`.
//! Console lines carry the driver's name (`virtio-blk:`, `ahci:`, `nvme:`), as when the
//! partition layer ran inside the driver.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod protocol;

#[cfg(any(test, target_os = "none"))]
#[path = "../../disk-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod disk_protocol;

#[cfg(any(test, target_os = "none"))]
#[path = "../../gpt.rs"]
#[allow(dead_code)] // the listing helpers are for tfs-client
mod gpt;

#[cfg(any(test, target_os = "none"))]
#[path = "../../boot-slots.rs"]
#[allow(dead_code)] // shared with the installer
mod boot_slots;

#[cfg(any(test, target_os = "none"))]
#[path = "../../volume-label.rs"]
#[allow(dead_code)] // the kinds' names are for the clients
mod volume_label;

#[cfg(target_os = "none")]
#[path = "../../block-serve.rs"]
mod serve;

#[cfg(target_os = "none")]
mod target {
    use crate::disk_protocol::{
        self as dp, ATTACH, FLAG_AUTO_FORMAT, FLAG_FAILED, FLAG_FLUSH, FLAG_READ_ONLY,
        FLAG_TABLE_WRITES, FLUSH, INFO, INFO_BYTES, INFO_MOST, MODEL, NAME, PROOF, PROOF_BYTES,
        READ, SLOT_SCRATCH, WINDOW_BYTES, WINDOW_PAGES, WRITE,
    };
    use crate::protocol::{ERR_IO, ERR_UNREADABLE};
    use crate::serve::{Boot, Mode, Others};
    use core::fmt::{self, Write};
    use libtoren::startup::Startup;
    use libtoren::wire::{HEADER_SIZE, u32_at, u64_at};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get,
        debug_write, flags, mem_create, rights, when_there_is_memory,
    };

    libtoren::entry!(run);

    /// The scratch window (the partition table's sectors). Nothing else is mapped there.
    const SCRATCH_VA: u64 = 0x3800_0000;
    /// How long one request to the driver may take. The driver's own device timeouts are
    /// shorter (5 s per device request, four of them for a full window, and 15 s for a flush);
    /// the file service waits longer for this server.
    const REQUEST_TIMEOUT_NS: u64 = 20_000_000_000;

    fn run(start: Startup<'_>) -> u32 {
        let (word, partition) = match start.args().split_once(" boot=") {
            Some((word, guid)) => (word, parse_guid(guid)),
            None => (start.args(), None),
        };
        let mode = match word {
            "serve" => Mode::Serve,
            "install" => Mode::Install,
            "update" => Mode::Update,
            "manage" => Mode::Manage,
            _ => {
                report(format_args!("part-server: FAIL unknown mode\n"));
                return 1;
            }
        };
        let (Some(disk), Some(block)) = (start.capability("disk"), start.capability("block"))
        else {
            report(format_args!(
                "part-server: FAIL missing disk or block endpoint\n"
            ));
            return 1;
        };
        let others = Others {
            foreign: start.capability("block-ro").map(Endpoint),
            fat: start.capability("block-fat").map(Endpoint),
            slot: start.capability("block-slot").map(Endpoint),
            conf: start.capability("block-conf").map(Endpoint),
            manage: start.capability("block-manage").map(Endpoint),
            swap: start.capability("block-swap").map(Endpoint),
        };
        let boot = partition
            .zip(start.capability("boot"))
            .map(|(partition, works)| Boot {
                partition,
                works: Notification(works),
            });
        let mut device = match Remote::open(Endpoint(disk)) {
            Ok(device) => device,
            Err(error) => {
                report(format_args!("part-server: FAIL {error}\n"));
                return 1;
            }
        };
        let name = device.name;
        let name = core::str::from_utf8(&name[..device.name_len]).unwrap_or("disk");
        // Which of the two the driver enforces (docs/STORAGE_DRIVERS.md "Partition layer").
        let table = match device.flags {
            f if f & FLAG_READ_ONLY != 0 => "read-only disk",
            f if f & FLAG_TABLE_WRITES == 0 => {
                "locked, written only from the install boot or by the disk manager"
            }
            _ if mode == Mode::Install => "writable (install boot)",
            _ if mode == Mode::Update => "writable (update boot, to convert an older layout)",
            _ => "writable (virtual test disk)",
        };
        report(format_args!("{name}: partition table: {table}\n"));
        let found = start.capability("found").map(Notification);
        match crate::serve::serve(
            &mut device,
            Endpoint(block),
            others,
            name,
            mode,
            boot,
            found,
        ) {
            Ok(()) => 0,
            Err(error) => {
                report(format_args!("{name}: FAIL {error}\n"));
                1
            }
        }
    }

    /// 32 hexadecimal digits. An all-zero GUID (no partition) gives `None` too.
    fn parse_guid(text: &str) -> Option<[u8; 16]> {
        let mut guid = [0u8; 16];
        let (pairs, []) = text.as_bytes().as_chunks::<2>() else {
            return None;
        };
        if pairs.len() != guid.len() {
            return None;
        }
        for (byte, pair) in guid.iter_mut().zip(pairs) {
            let digit = |c: u8| char::from(c).to_digit(16);
            *byte = (digit(pair[0])? * 16 + digit(pair[1])?) as u8;
        }
        (guid != [0; 16]).then_some(guid)
    }

    /// The driver's disk, through its raw disk service.
    struct Remote {
        endpoint: Endpoint,
        sectors: u64,
        sector_size: u64,
        flags: u32,
        /// The bytes that the device gets at once.
        most: u32,
        model: [u8; MODEL],
        model_len: usize,
        name: [u8; NAME],
        name_len: usize,
        /// After an error from the driver (or the driver's end) nothing is sent any more.
        failed: bool,
        /// The table key, during a change that the disk manager makes.
        key: Option<OwnedHandle>,
        /// Keeps the scratch window alive.
        _scratch: OwnedHandle,
    }

    impl Remote {
        /// Create and attach the scratch window, then ask the driver about the disk.
        fn open(endpoint: Endpoint) -> Result<Self, &'static str> {
            let memory = mem_create(WINDOW_PAGES).map_err(|_| "no memory for the window")?;
            // SAFETY: SCRATCH_VA.. is reserved for the window; it is accessed through raw
            // pointers only.
            let pages = unsafe {
                libtoren::mem_map_object(memory.handle(), libtoren::window(SCRATCH_VA), true)
            }
            .map_err(|_| "window mapping failed")?;
            if pages != WINDOW_PAGES {
                return Err("window has the wrong size");
            }
            let shared = memory
                .handle()
                .derive(
                    rights::READ | rights::WRITE | rights::MAP,
                    flags::TRANSFERABLE,
                )
                .map_err(|_| "window capability")?;
            let mut remote = Remote {
                endpoint,
                sectors: 0,
                sector_size: 0,
                flags: 0,
                most: 0,
                model: [0; MODEL],
                model_len: 0,
                name: [0; NAME],
                name_len: 0,
                failed: false,
                key: None,
                _scratch: memory,
            };
            let mut info = [0u8; INFO_BYTES];
            let len = call(&remote.endpoint, INFO, &[], None, &mut info)
                .map_err(|_| "the disk driver does not answer INFO")?;
            let (Some(sectors), Some(size), Some(flags), INFO_BYTES) =
                (u64_at(&info, 0), u32_at(&info, 8), u32_at(&info, 12), len)
            else {
                return Err("malformed INFO reply");
            };
            remote.sectors = sectors;
            remote.sector_size = u64::from(size);
            remote.flags = flags;
            remote.model_len = text(&info[16..16 + MODEL], &mut remote.model);
            remote.name_len = text(&info[16 + MODEL..INFO_MOST], &mut remote.name);
            remote.most = u32_at(&info, INFO_MOST).unwrap_or(0);
            remote.failed = flags & FLAG_FAILED != 0;
            call(
                &remote.endpoint,
                ATTACH,
                &SLOT_SCRATCH.to_le_bytes(),
                Some(shared.handle()),
                &mut [0; 4],
            )
            .map_err(|_| "the disk driver refused the window")?;
            Ok(remote)
        }

        /// One transfer. Any error but sectors that cannot be read fails the disk closed.
        fn transfer(
            &mut self,
            op: u32,
            sector: u64,
            count: u64,
            slot: u32,
            offset: u64,
        ) -> Result<(), &'static str> {
            if self.failed {
                return Err("the disk failed earlier");
            }
            let (Ok(count), Ok(offset)) = (u32::try_from(count), u32::try_from(offset)) else {
                return Err("request too large");
            };
            // The key opens nothing but the table: only what this server itself writes goes that way.
            let endpoint = match &self.key {
                Some(key) if op == WRITE && slot == SLOT_SCRATCH => &Endpoint(key.handle()),
                _ => &self.endpoint,
            };
            let mut payload = [0u8; 20];
            payload[..8].copy_from_slice(&sector.to_le_bytes());
            payload[8..12].copy_from_slice(&count.to_le_bytes());
            payload[12..16].copy_from_slice(&slot.to_le_bytes());
            payload[16..20].copy_from_slice(&offset.to_le_bytes());
            call(endpoint, op, &payload, None, &mut []).map_err(|code| {
                self.failed = code != ERR_UNREADABLE;
                match code {
                    ERR_UNREADABLE => "the disk cannot read some sectors",
                    ERR_IO => "the disk driver reports a device error",
                    _ => "the disk driver refused a request",
                }
            })?;
            Ok(())
        }

        /// Whole sectors in `len` bytes from `sector`, all on the disk and in one window.
        fn scratch_count(&self, sector: u64, len: usize) -> Result<u64, &'static str> {
            let len = len as u64;
            let count = len / self.sector_size.max(1);
            if count == 0 || !len.is_multiple_of(self.sector_size) || len > WINDOW_BYTES {
                return Err("buffer is not whole sectors of one window");
            }
            match sector.checked_add(count) {
                Some(end) if end <= self.sectors => Ok(count),
                _ => Err("request beyond disk end"),
            }
        }
    }

    impl crate::serve::Device for Remote {
        fn sector_size(&self) -> u64 {
            self.sector_size
        }
        fn sectors(&self) -> u64 {
            self.sectors
        }
        fn is_read_only(&self) -> bool {
            self.flags & FLAG_READ_ONLY != 0
        }
        fn can_flush(&self) -> bool {
            self.flags & FLAG_FLUSH != 0
        }
        fn auto_format(&self) -> bool {
            self.flags & FLAG_AUTO_FORMAT != 0
        }
        fn most(&self) -> u32 {
            self.most
        }
        fn model(&self) -> &str {
            core::str::from_utf8(&self.model[..self.model_len]).unwrap_or("")
        }
        fn attach(&mut self, slot: u32, window: Handle) -> Result<u64, u32> {
            if self.failed {
                let _ = window.close();
                return Err(ERR_IO);
            }
            let mut size = [0; 4];
            let result = call(
                &self.endpoint,
                ATTACH,
                &slot.to_le_bytes(),
                Some(window),
                &mut size,
            )
            .map(|_| u64::from(u32::from_le_bytes(size)));
            if result == Err(ERR_IO) {
                self.failed = true;
            }
            result
        }
        fn goes_on(&self) -> bool {
            !self.failed
        }
        fn read(
            &mut self,
            sector: u64,
            count: u64,
            slot: u32,
            offset: u64,
        ) -> Result<(), &'static str> {
            self.transfer(READ, sector, count, slot, offset)
        }
        fn write(
            &mut self,
            sector: u64,
            count: u64,
            slot: u32,
            offset: u64,
        ) -> Result<(), &'static str> {
            self.transfer(WRITE, sector, count, slot, offset)
        }
        fn flush(&mut self) -> Result<(), &'static str> {
            if self.failed {
                return Err("the disk failed earlier");
            }
            call(&self.endpoint, FLUSH, &[], None, &mut []).map_err(|_| {
                self.failed = true;
                "the disk driver could not flush"
            })?;
            Ok(())
        }
        fn unlock_table(&mut self, key: Handle) -> bool {
            let key = OwnedHandle::from_received(key);
            // Another disk's key would write this disk's table there. The driver shows what is in the window of the disk
            // that the key opens: only this server knows the number.
            let mut number = [0u8; PROOF_BYTES];
            if libtoren::random_fill(&mut number).is_err() {
                return false;
            }
            // SAFETY: the scratch window is mapped and larger.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    number.as_ptr(),
                    libtoren::window(SCRATCH_VA) as *mut u8,
                    PROOF_BYTES,
                )
            };
            let mut shown = [0u8; PROOF_BYTES];
            let told = call(&Endpoint(key.handle()), PROOF, &[], None, &mut shown);
            let fits = told == Ok(PROOF_BYTES) && shown == number;
            if fits {
                self.key = Some(key);
            }
            fits
        }
        fn lock_table(&mut self) {
            self.key = None;
        }
        fn read_buf(&mut self, sector: u64, buf: &mut [u8]) -> Result<(), &'static str> {
            let count = self.scratch_count(sector, buf.len())?;
            self.transfer(READ, sector, count, SLOT_SCRATCH, 0)?;
            // SAFETY: the scratch window is mapped and at least `buf.len()` bytes
            // (`scratch_count`); the driver is done with it until the next request.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    libtoren::window(SCRATCH_VA) as *const u8,
                    buf.as_mut_ptr(),
                    buf.len(),
                )
            };
            Ok(())
        }
        fn write_buf(&mut self, sector: u64, buf: &[u8]) -> Result<(), &'static str> {
            let count = self.scratch_count(sector, buf.len())?;
            // SAFETY: as in `read_buf`.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf.as_ptr(),
                    libtoren::window(SCRATCH_VA) as *mut u8,
                    buf.len(),
                )
            };
            self.transfer(WRITE, sector, count, SLOT_SCRATCH, 0)
        }
    }

    /// Copy the zero-padded ASCII text in `from` into `to`; its length.
    fn text(from: &[u8], to: &mut [u8]) -> usize {
        let mut len = 0;
        for (&b, d) in from.iter().zip(to.iter_mut()) {
            if b == 0 || !b.is_ascii() {
                break;
            }
            *d = b;
            len += 1;
        }
        len
    }

    /// One request to the driver: `op` with `payload` (and `cap`, which moves), the reply
    /// payload into `out`. `Err` is the driver's error code, or `ERR_IO` when the call itself
    /// failed (the driver is gone or does not answer in time).
    fn call(
        endpoint: &Endpoint,
        op: u32,
        payload: &[u8],
        cap: Option<Handle>,
        out: &mut [u8],
    ) -> Result<usize, u32> {
        let mut buffer = [0u8; 256];
        let len = dp::encode(&mut buffer, op, payload.len()).map_err(|_| dp::ERR_MALFORMED)?;
        buffer[HEADER_SIZE..len].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer).map_err(|_| ERR_IO)?;
        message.set_len(len).map_err(|_| ERR_IO)?;
        if let Some(cap) = cap {
            message.push_cap(cap).map_err(|_| ERR_IO)?;
        }
        let deadline = clock_get()
            .ok()
            .and_then(|now| now.checked_add(REQUEST_TIMEOUT_NS))
            .map_or(Deadline::Never, Deadline::At);
        // Without a window to pass on a request can be sent again.
        let sent = match cap {
            None => when_there_is_memory(|| endpoint.call(&mut message, deadline)),
            Some(_) => endpoint.call(&mut message, deadline),
        };
        match sent {
            Ok(()) => {}
            // The window could not be passed on (not transferable, wrong kind): the client's
            // mistake, not the disk's.
            Err(Error::CapDenied | Error::InvalidArgument) if cap.is_some() => {
                return Err(dp::ERR_MALFORMED);
            }
            Err(_) => return Err(ERR_IO),
        }
        for handle in message.caps() {
            let _ = handle.close();
        }
        let packet = dp::decode(message.bytes()).map_err(|_| ERR_IO)?;
        match packet.op {
            dp::OK if packet.payload.len() <= out.len() => {
                out[..packet.payload.len()].copy_from_slice(packet.payload);
                Ok(packet.payload.len())
            }
            dp::FAILURE => Err(u32_at(packet.payload, 0).unwrap_or(ERR_IO)),
            _ => Err(ERR_IO),
        }
    }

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

#[cfg(test)]
mod tests {
    use crate::disk_protocol::{metadata_zones, touches_table};

    #[test]
    fn drivers_fence_the_zones_the_parser_requires() {
        for size in [512, 4096] {
            for sectors in [1 << 17, 1 << 20, (1 << 20) + 7] {
                let zones = metadata_zones(size, sectors);
                assert_eq!(zones, crate::gpt::metadata_zones(size, sectors));
                let (head_end, tail_start) = zones;
                // Every sector of a standard GPT is fenced...
                assert!(touches_table(size, sectors, 0, 1));
                assert!(touches_table(size, sectors, 1, 1));
                assert!(touches_table(size, sectors, head_end - 1, 1));
                assert!(touches_table(size, sectors, tail_start, 1));
                assert!(touches_table(size, sectors, sectors - 1, 1));
                // ... also by a write that only ends in it ...
                assert!(touches_table(size, sectors, tail_start - 4, 8));
                // ... and the usable range of a table Toren writes is not.
                let (first, last) = crate::gpt::new_partition(size, sectors).unwrap();
                assert!(!touches_table(size, sectors, first, last - first + 1));
                assert!(!touches_table(
                    size,
                    sectors,
                    head_end,
                    tail_start - head_end
                ));
            }
        }
    }
}
