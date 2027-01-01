// SPDX-License-Identifier: MIT OR Apache-2.0
//! `fsread`: one command against a foreign file system on the disk (FAT, exFAT, ext2/3/4, NTFS;
//! `../foreign-fs`), then exit. The user shell starts it for `foreign` with the command as its
//! arguments, and the test cases through the kernel. Capabilities:
//!
//! - `block-ro`: the disk driver's read-only endpoint (`../block-protocol.rs`). It serves any
//!   partition except Toren's own, and can never write.
//! - `tfs` (optional): the file service, for `copy` into TFS.
//! - `block-fat` (optional): the partition server's FAT/exFAT write endpoint, for `put`,
//!   `mkdir` and `rm` (FAT and exFAT only) and the hidden `fatcheck` and `fatdeny` test commands.
//!   The user shell passes it only for those commands; every other command runs without it.
//! - `log` or `file` (optional, from the kernel): the text for `putlog`, read-only, or the room for
//!   `readupdate`.
//!
//! Its own process, never the file service's: the file system parsers read whatever a foreign
//! disk holds, and a fault or panic in them (docs/FOREIGN_FS.md, "Known upstream panics") ends
//! only this command. Output goes to the console (`debug_write`), with control characters from
//! the disk replaced; the exit code is 0 on success and 1 on any error.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod text;

#[cfg(target_os = "none")]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;

#[cfg(target_os = "none")]
#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the server
mod tfsproto;

#[cfg(target_os = "none")]
#[path = "../../gpt.rs"]
#[allow(dead_code)] // only the type names are used here
mod gpt;

#[cfg(target_os = "none")]
mod heap;

#[cfg(target_os = "none")]
mod target {
    extern crate alloc;

    use crate::blockproto::{
        self, D_COUNT, D_DRIVER, D_MODEL, D_SECTOR_SIZE, D_SECTORS, D_STATUS, D_TABLE, DESCRIBE,
        DESCRIBE_HEADER, ERR_DENIED, ERR_NO_VOLUME, FAILURE, OK, OPEN, R_FIRST, R_LAST, R_MBR_TYPE,
        R_NUMBER, R_TYPE, RECORD, TABLE_GPT, TABLE_MBR, TABLE_NONE, WINDOW_BYTES, WINDOW_PAGES,
    };
    use crate::text::{Clean, Command, Date, Size, UPDATE, UPDATE_FOUND, UPDATE_MAX, USAGE};
    use crate::tfsproto;
    use alloc::string::String;
    use core::fmt::Write;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use foreign_fs::{EntryKind, Error as FsError, IoError, Volume, WritableVolume};
    use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE, u32_at, u64_at};
    use libtoren::{
        Deadline, Endpoint, Handle, Message, OwnedHandle, clock_get, debug_write, flags,
        mem_create, rights, startup::Startup,
    };

    libtoren::entry!(run);

    /// The window's address; nothing else is mapped there.
    const WINDOW_VA: u64 = 0x3800_0000;
    /// The worker thread's stack: the parsers recurse more than the 16 KiB start stack allows.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 1024 * 1024;
    /// How long one driver or file service request may take. The partition server has its own limit for the disk, and several requests of others can come first (tfs-server/src/block.rs).
    const REQUEST_TIMEOUT_NS: u64 = 120_000_000_000;
    /// `copy` writes TFS in pieces of this many bytes (one commit each).
    const COPY_PIECE: usize = 3072;
    /// The largest file `cat` prints.
    const CAT_MAX: u64 = 4 << 20;

    static BLOCK: AtomicU32 = AtomicU32::new(0);
    static TFS: AtomicU32 = AtomicU32::new(0);
    static FAT: AtomicU32 = AtomicU32::new(0);
    /// `putlog`'s text, or `readupdate`'s room: a memory capability.
    static MEMORY: AtomicU32 = AtomicU32::new(0);
    /// Where they map it: above the window, below nothing else of this process.
    const MEMORY_VA: u64 = 0x4000_0000;
    static ARGS: ArgsBuf = ArgsBuf(core::cell::UnsafeCell::new([0; 512]));
    static ARGS_LEN: AtomicUsize = AtomicUsize::new(0);

    struct ArgsBuf(core::cell::UnsafeCell<[u8; 512]>);
    // SAFETY: written once by `run` before the worker starts, then only read.
    unsafe impl Sync for ArgsBuf {}

    /// Console output, buffered.
    struct Out {
        buf: [u8; 1024],
        len: usize,
    }

    impl Out {
        const fn new() -> Self {
            Out {
                buf: [0; 1024],
                len: 0,
            }
        }
        fn flush(&mut self) {
            if let Ok(s) = core::str::from_utf8(&self.buf[..self.len]) {
                let _ = debug_write(s);
            }
            self.len = 0;
        }
    }

    impl Write for Out {
        fn write_str(&mut self, mut s: &str) -> core::fmt::Result {
            while !s.is_empty() {
                if self.len == self.buf.len() {
                    self.flush();
                }
                let mut n = s.len().min(self.buf.len() - self.len);
                while !s.is_char_boundary(n) {
                    n -= 1;
                }
                if n == 0 {
                    self.flush();
                    continue;
                }
                self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
                self.len += n;
                s = &s[n..];
            }
            Ok(())
        }
    }

    fn run(start: Startup<'_>) -> u32 {
        let Some(block) = start.capability("block-ro") else {
            let _ = debug_write("fsread: no disk to read (no block-ro capability)\n");
            return 1;
        };
        BLOCK.store(block.raw(), Ordering::Release);
        if let Some(tfs) = start.capability("tfs") {
            TFS.store(tfs.raw(), Ordering::Release);
        }
        if let Some(fat) = start.capability("block-fat") {
            FAT.store(fat.raw(), Ordering::Release);
        }
        if let Some(memory) = start.capability("log").or(start.capability("file")) {
            MEMORY.store(memory.raw(), Ordering::Release);
        }
        let args = start.args().as_bytes();
        if args.len() > 512 {
            let _ = debug_write("fsread: command too long\n");
            return 1;
        }
        // SAFETY: the worker does not exist yet; nothing else touches `ARGS`.
        unsafe { (&mut *ARGS.0.get())[..args.len()].copy_from_slice(args) };
        ARGS_LEN.store(args.len(), Ordering::Release);
        if crate::heap::init().is_err() {
            let _ = debug_write("fsread: no memory for the heap\n");
            return 1;
        }
        // SAFETY: STACK_BASE.. is reserved for the worker's stack.
        let started = unsafe {
            libtoren::mem_map(
                libtoren::window(STACK_BASE),
                STACK_SIZE,
                crate::heap::MAP_WRITE,
            )
            .and_then(|_| {
                libtoren::thread_create(
                    worker_start as *const () as u64,
                    libtoren::window(STACK_BASE) + STACK_SIZE,
                    0,
                )
            })
        };
        if started.is_err() {
            let _ = debug_write("fsread: no worker thread\n");
            return 1;
        }
        // The worker ends the process with its exit code.
        libtoren::thread_exit()
    }

    libtoren::thread_entry!("fsread_worker_start", worker_main);
    unsafe extern "C" {
        #[link_name = "fsread_worker_start"]
        fn worker_start();
    }

    extern "C" fn worker_main(_: u64) -> ! {
        let len = ARGS_LEN.load(Ordering::Acquire);
        // SAFETY: written before the worker started, read-only since.
        let bytes = unsafe { &(&*ARGS.0.get())[..len] };
        let mut out = Out::new();
        let args = core::str::from_utf8(bytes).ok();
        let code = match args.and_then(crate::text::parse) {
            Some(command) => match execute(command, &mut out) {
                Ok(code) => code,
                Err(Fail::NoneHere(_)) => 3,
                Err(Fail::TwoHere(_)) => 4,
                Err(why) => {
                    let _ = writeln!(out, "foreign: {why}");
                    1
                }
            },
            None if args.is_some_and(|a| a.starts_with("putlog ")) => {
                // The hardware test's own call: say what was wrong, not the user's usage.
                let _ = writeln!(
                    out,
                    "foreign: putlog: invalid size or log name (1-{} of A-Z a-z 0-9 . - _): {}",
                    crate::text::MAX_LOG_NAME,
                    Clean(args.unwrap_or(""), false)
                );
                1
            }
            None => {
                let _ = writeln!(out, "{USAGE}");
                1
            }
        };
        out.flush();
        libtoren::exit(code)
    }

    /// Why a command failed, for its last line.
    enum Fail {
        Fs(FsError),
        Block(u32),
        Tfs(u32),
        Text(&'static str),
        /// `findlog`, `putlog` and `findupdate`: these have an exit status each, since the caller
        /// has other disks to look at.
        NoneHere(&'static str),
        TwoHere(&'static str),
    }

    impl core::fmt::Display for Fail {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            match self {
                Fail::Fs(e) => write!(f, "{e}"),
                Fail::Block(ERR_DENIED) => f.write_str("Toren's own partition is not read here"),
                Fail::Block(ERR_NO_VOLUME) => f.write_str("no such partition (see `foreign`)"),
                Fail::Block(blockproto::ERR_IO) => f.write_str("the disk could not be read"),
                Fail::Block(blockproto::ERR_READ_ONLY) => f.write_str("the disk is read-only"),
                Fail::Block(code) => write!(f, "the disk driver refused the request ({code})"),
                Fail::Tfs(code) => write!(f, "TFS: {}", tfsproto::error_text(*code)),
                Fail::Text(text) => f.write_str(text),
                Fail::NoneHere(what) => write!(f, "no {what}"),
                Fail::TwoHere(what) => write!(f, "more than one {what}"),
            }
        }
    }

    impl From<FsError> for Fail {
        fn from(e: FsError) -> Self {
            Fail::Fs(e)
        }
    }

    fn deadline() -> Deadline {
        clock_get()
            .ok()
            .and_then(|now| now.checked_add(REQUEST_TIMEOUT_NS))
            .map_or(Deadline::Never, Deadline::At)
    }

    /// One block protocol request; the reply payload into `out`.
    fn block_call(
        endpoint: Endpoint,
        op: u32,
        payload: &[u8],
        cap: Option<Handle>,
        out: &mut [u8],
    ) -> Result<usize, u32> {
        let mut buffer = [0u8; MAX_MESSAGE];
        let len = blockproto::encode(&mut buffer, op, payload.len())
            .map_err(|_| blockproto::ERR_MALFORMED)?;
        buffer[HEADER_SIZE..len].copy_from_slice(payload);
        let mut message = Message::new(&mut buffer).map_err(|_| blockproto::ERR_IO)?;
        message.set_len(len).map_err(|_| blockproto::ERR_IO)?;
        if let Some(cap) = cap {
            message.push_cap(cap).map_err(|_| blockproto::ERR_IO)?;
        }
        endpoint
            .call(&mut message, deadline())
            .map_err(|_| blockproto::ERR_IO)?;
        for handle in message.caps() {
            let _ = handle.close();
        }
        let packet = blockproto::decode(message.bytes()).map_err(|_| blockproto::ERR_IO)?;
        match packet.op {
            OK if packet.payload.len() <= out.len() => {
                out[..packet.payload.len()].copy_from_slice(packet.payload);
                Ok(packet.payload.len())
            }
            FAILURE => Err(u32_at(packet.payload, 0).unwrap_or(blockproto::ERR_IO)),
            _ => Err(blockproto::ERR_IO),
        }
    }

    /// One partition, opened read-only through the window.
    struct Partition {
        endpoint: Endpoint,
        /// Keeps the window's memory while it is mapped.
        _window: OwnedHandle,
        sector: u64,
        sectors: u64,
    }

    impl Partition {
        /// Open partition `number` (as `DESCRIBE` lists it). Only one may be open at a time:
        /// the window lies at a fixed address.
        fn open(endpoint: Endpoint, number: u32) -> Result<Self, u32> {
            let memory = mem_create(WINDOW_PAGES).map_err(|_| blockproto::ERR_IO)?;
            // SAFETY: WINDOW_VA.. is reserved for the window; accessed through raw pointers.
            let pages = unsafe {
                libtoren::mem_map_object(memory.handle(), libtoren::window(WINDOW_VA), true)
            }
            .map_err(|_| blockproto::ERR_IO)?;
            let partition = Partition {
                endpoint,
                _window: memory,
                sector: 0,
                sectors: 0,
            };
            if pages != WINDOW_PAGES {
                return Err(blockproto::ERR_IO);
            }
            let shared = partition
                ._window
                .handle()
                .derive(
                    rights::READ | rights::WRITE | rights::MAP,
                    flags::TRANSFERABLE,
                )
                .map_err(|_| blockproto::ERR_IO)?;
            let mut reply = [0u8; 16];
            let len = block_call(
                endpoint,
                OPEN,
                &number.to_le_bytes(),
                Some(shared.handle()),
                &mut reply,
            )?;
            let (Some(sectors), Some(sector), 16) = (u64_at(&reply, 0), u32_at(&reply, 8), len)
            else {
                return Err(blockproto::ERR_IO);
            };
            let sector = u64::from(sector);
            if !(512..=4096).contains(&sector) || !sector.is_power_of_two() {
                return Err(blockproto::ERR_IO);
            }
            let mut partition = partition;
            partition.sector = sector;
            partition.sectors = sectors;
            Ok(partition)
        }
    }

    impl Drop for Partition {
        fn drop(&mut self) {
            // SAFETY: the window mapped by `open`; nothing refers to it any more.
            let _ = unsafe { libtoren::mem_unmap(libtoren::window(WINDOW_VA), WINDOW_BYTES) };
        }
    }

    impl foreign_fs::Disk for Partition {
        fn size(&self) -> u64 {
            self.sectors.saturating_mul(self.sector)
        }

        fn read_block(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), IoError> {
            let end = offset.checked_add(buf.len() as u64).ok_or(IoError)?;
            if buf.len() > WINDOW_BYTES as usize || end > self.size() {
                return Err(IoError);
            }
            let first = offset / self.sector;
            let last = end.div_ceil(self.sector);
            let count = u32::try_from(last - first).map_err(|_| IoError)?;
            if count == 0 {
                return Ok(());
            }
            let mut payload = [0u8; 16];
            payload[..8].copy_from_slice(&first.to_le_bytes());
            payload[8..12].copy_from_slice(&count.to_le_bytes());
            block_call(self.endpoint, blockproto::READ, &payload, None, &mut [])
                .map_err(|_| IoError)?;
            let skip = (offset - first * self.sector) as usize;
            // SAFETY: the window is mapped (16 pages) and holds `count` sectors from offset 0,
            // `skip + buf.len()` bytes of them at most.
            let window = unsafe {
                core::slice::from_raw_parts(
                    libtoren::window(WINDOW_VA) as *const u8,
                    WINDOW_BYTES as usize,
                )
            };
            buf.copy_from_slice(&window[skip..skip + buf.len()]);
            Ok(())
        }
    }

    impl foreign_fs::DiskWrite for Partition {
        fn write_block(&mut self, offset: u64, buf: &[u8]) -> Result<(), IoError> {
            let end = offset.checked_add(buf.len() as u64).ok_or(IoError)?;
            // Whole sectors only: the library writes whole 4 KiB blocks (or the partition's
            // last, shorter one), so this holds for every sector size up to 4 KiB.
            if buf.len() > WINDOW_BYTES as usize
                || end > foreign_fs::Disk::size(self)
                || !offset.is_multiple_of(self.sector)
                || !(buf.len() as u64).is_multiple_of(self.sector)
            {
                return Err(IoError);
            }
            let count = u32::try_from(buf.len() as u64 / self.sector).map_err(|_| IoError)?;
            if count == 0 {
                return Ok(());
            }
            // SAFETY: the window is mapped (16 pages); the server reads it only during WRITE.
            let window = unsafe {
                core::slice::from_raw_parts_mut(
                    libtoren::window(WINDOW_VA) as *mut u8,
                    WINDOW_BYTES as usize,
                )
            };
            window[..buf.len()].copy_from_slice(buf);
            let mut payload = [0u8; 16];
            payload[..8].copy_from_slice(&(offset / self.sector).to_le_bytes());
            payload[8..12].copy_from_slice(&count.to_le_bytes());
            block_call(self.endpoint, blockproto::WRITE, &payload, None, &mut [])
                .map(|_| ())
                .map_err(|_| IoError)
        }

        fn flush(&mut self) -> Result<(), IoError> {
            block_call(self.endpoint, blockproto::FLUSH, &[], None, &mut [])
                .map(|_| ())
                .map_err(|_| IoError)
        }
    }

    const LOGS: &str = "TOREN-LOGS partition";

    /// The exit status.
    fn execute(command: Command<'_>, out: &mut Out) -> Result<u32, Fail> {
        match command {
            Command::FindUpdate => {
                let (_, size) = find_update(disk()?)?;
                Ok(UPDATE_FOUND + size.div_ceil(4096) as u32)
            }
            command => execute_plain(command, out).map(|()| 0),
        }
    }

    fn disk() -> Result<Endpoint, Fail> {
        Handle::from_raw(BLOCK.load(Ordering::Acquire))
            .map(Endpoint)
            .map_err(|_| Fail::Text("no disk"))
    }

    fn execute_plain(command: Command<'_>, out: &mut Out) -> Result<(), Fail> {
        let endpoint = disk()?;
        match command {
            Command::List => list(endpoint, out),
            Command::Ls { part, path } => {
                let mut volume = open(endpoint, part)?;
                ls(&mut volume, path, out)
            }
            Command::Cat { part, path } => {
                let mut volume = open(endpoint, part)?;
                cat(&mut volume, path, out)
            }
            Command::Limits { part } => limits(endpoint, part, out),
            Command::FatCheck { part } | Command::FatDeny { part } => {
                let fat = Endpoint(
                    Handle::from_raw(FAT.load(Ordering::Acquire))
                        .map_err(|_| Fail::Text("no FAT write endpoint"))?,
                );
                if matches!(command, Command::FatCheck { .. }) {
                    fat_check(fat, part, out)
                } else {
                    match Partition::open(fat, part) {
                        // Refused for the partition, or for the whole disk.
                        Err(ERR_DENIED | blockproto::ERR_READ_ONLY) => {
                            let _ = writeln!(out, "fatdeny: partition {part}: refused");
                            Ok(())
                        }
                        Err(code) => Err(Fail::Block(code)),
                        Ok(_) => Err(Fail::Text(
                            "the FAT endpoint opened a partition it must refuse",
                        )),
                    }
                }
            }
            Command::Copy { part, from, to } => {
                let tfs = Handle::from_raw(TFS.load(Ordering::Acquire))
                    .map_err(|_| Fail::Text("no file service to copy into"))?;
                let mut volume = open(endpoint, part)?;
                copy(&mut volume, from, Endpoint(tfs), to, out)
            }
            Command::Put { part, from, to } => {
                let tfs = Handle::from_raw(TFS.load(Ordering::Acquire))
                    .map_err(|_| Fail::Text("no file service to copy from"))?;
                put(fat_endpoint()?, part, Endpoint(tfs), from, to, out)
            }
            Command::Mkdir { part, path } => {
                let mut volume = open_writable(fat_endpoint()?, part)?;
                let result = volume.create_dir(path);
                finish(volume, result, out)?;
                let _ = writeln!(out, "created {}", Clean(path, false));
                Ok(())
            }
            Command::FindLog => log_partition(fat_endpoint()?).map(|_| ()),
            Command::PutLog { size, name } => put_log(fat_endpoint()?, size, name, out),
            // `execute` has it.
            Command::FindUpdate => Ok(()),
            Command::ReadUpdate => read_update(endpoint, out),
            Command::Rm { part, path } => {
                let mut volume = open_writable(fat_endpoint()?, part)?;
                let result = volume.remove(path);
                finish(volume, result, out)?;
                let _ = writeln!(out, "removed {}", Clean(path, false));
                Ok(())
            }
        }
    }

    /// `putlog`: the number of the one GPT partition named `TOREN-LOGS` on the `block-fat`
    /// endpoint's disk.
    fn log_partition(endpoint: Endpoint) -> Result<u32, Fail> {
        const NAME: &[u8] = b"TOREN-LOGS";
        let mut reply = [0u8; MAX_MESSAGE];
        let mut from = 0u32;
        let mut found = None;
        loop {
            let len = block_call(endpoint, DESCRIBE, &from.to_le_bytes(), None, &mut reply)
                .map_err(Fail::Block)?;
            let reply = &reply[..len];
            if len < DESCRIBE_HEADER || reply[D_TABLE] != TABLE_GPT {
                return Err(Fail::NoneHere(LOGS));
            }
            let count = u32_at(reply, D_COUNT).unwrap_or(0) as usize;
            if count == 0 || DESCRIBE_HEADER + count * RECORD > len {
                break;
            }
            for r in reply[DESCRIBE_HEADER..]
                .as_chunks::<RECORD>()
                .0
                .iter()
                .take(count)
            {
                // UTF-16LE, zero-padded: the ASCII name, then a zero unit or the end.
                let name = &r[blockproto::R_NAME..blockproto::R_NAME + 72];
                let matches = name
                    .chunks(2)
                    .take(NAME.len() + 1)
                    .enumerate()
                    .all(|(i, unit)| unit == [*NAME.get(i).unwrap_or(&0), 0]);
                if matches {
                    if found.is_some() {
                        return Err(Fail::TwoHere(LOGS));
                    }
                    found = u32_at(r, R_NUMBER);
                }
            }
            from = from.saturating_add(count as u32);
        }
        found.ok_or(Fail::NoneHere(LOGS))
    }

    /// The partition with the one [`UPDATE`] on this disk, and the file's size.
    fn find_update(endpoint: Endpoint) -> Result<(u32, u64), Fail> {
        let mut reply = [0u8; MAX_MESSAGE];
        let mut from = 0u32;
        let mut found = None;
        let mut look = |part| {
            // What cannot be read has no file for us: a Toren partition, unknown contents.
            let entry = open(endpoint, part).and_then(|mut v| Ok(v.metadata(UPDATE)?));
            match entry {
                Ok(e) if e.kind != EntryKind::File => Ok(()),
                Ok(_) if found.is_some() => Err(Fail::TwoHere(UPDATE)),
                Ok(e) if e.size == 0 || e.size > UPDATE_MAX => Err(Fail::Text(
                    "/toren.update does not have the size of an update",
                )),
                Ok(e) => {
                    found = Some((part, e.size));
                    Ok(())
                }
                Err(_) => Ok(()),
            }
        };
        loop {
            let len = block_call(endpoint, DESCRIBE, &from.to_le_bytes(), None, &mut reply)
                .map_err(Fail::Block)?;
            let reply = &reply[..len];
            if len < DESCRIBE_HEADER {
                return Err(Fail::Text("malformed DESCRIBE reply"));
            }
            if reply[D_TABLE] == TABLE_NONE {
                look(0)?;
                break;
            }
            let count = u32_at(reply, D_COUNT).unwrap_or(0) as usize;
            if count == 0 || DESCRIBE_HEADER + count * RECORD > len {
                break;
            }
            let records = reply[DESCRIBE_HEADER..].as_chunks::<RECORD>().0;
            for r in records.iter().take(count) {
                look(u32_at(r, R_NUMBER).unwrap_or(0))?;
            }
            from = from.saturating_add(count as u32);
        }
        found.ok_or(Fail::NoneHere(UPDATE))
    }

    /// Read the update file into the kernel's memory object.
    fn read_update(endpoint: Endpoint, out: &mut Out) -> Result<(), Fail> {
        /// Read at once: each time its place is looked up from the file's start.
        const PIECE: usize = 1 << 20;
        let memory = Handle::from_raw(MEMORY.load(Ordering::Acquire))
            .map_err(|_| Fail::Text("no room for the file"))?;
        // SAFETY: MEMORY_VA.. is reserved for this one mapping.
        let pages = unsafe { libtoren::mem_map_object(memory, libtoren::window(MEMORY_VA), true) }
            .map_err(|_| Fail::Text("room not mappable"))?;
        // SAFETY: mapped writable above; no other program has the object while this one runs.
        let room = unsafe {
            core::slice::from_raw_parts_mut(
                libtoren::window(MEMORY_VA) as *mut u8,
                pages as usize * 4096,
            )
        };
        let (part, size) = find_update(endpoint)?;
        if size.div_ceil(4096) != pages {
            return Err(Fail::Text("the file changed"));
        }
        let _ = writeln!(
            out,
            "Reading {} ({}) from the USB stick ...",
            &UPDATE[1..],
            Size(size)
        );
        out.flush();
        let mut volume = open(endpoint, part)?;
        let mut at = 0;
        for piece in room[..size as usize].chunks_mut(PIECE) {
            let n = volume.read(UPDATE, at, piece)?;
            if n != piece.len() {
                return Err(Fail::Text("the file ended too early"));
            }
            at += n as u64;
        }
        Ok(())
    }

    fn put_log(fat: Endpoint, size: u64, name: &str, out: &mut Out) -> Result<(), Fail> {
        let log = Handle::from_raw(MEMORY.load(Ordering::Acquire))
            .map_err(|_| Fail::Text("no log to write"))?;
        // SAFETY: MEMORY_VA.. is reserved for this one mapping.
        let pages = unsafe { libtoren::mem_map_object(log, libtoren::window(MEMORY_VA), false) }
            .map_err(|_| Fail::Text("log not mappable"))?;
        if size > pages * 4096 {
            return Err(Fail::Text("log size beyond its memory"));
        }
        // SAFETY: mapped read-only above, `size` bytes checked; nothing writes it.
        let text = unsafe {
            core::slice::from_raw_parts(libtoren::window(MEMORY_VA) as *const u8, size as usize)
        };
        let part = log_partition(fat)?;
        let mut volume = open_writable(fat, part)?;
        let path = alloc::format!("/{name}");
        let mut offset = 0usize;
        let result = volume.create_file(&path, &mut |buf: &mut [u8]| {
            let n = (text.len() - offset).min(buf.len());
            buf[..n].copy_from_slice(&text[offset..offset + n]);
            offset += n;
            Ok(n)
        });
        let result = match result {
            Ok(n) if n != size => Err(FsError::Source),
            other => other,
        };
        finish(volume, result, out)?;
        let _ = writeln!(
            out,
            "log written: partition {part} {} ({size} bytes)",
            Clean(&path, false)
        );
        Ok(())
    }

    /// A block request's result without its reply: `OK`, or the driver's error code.
    type Outcome = Result<(), u32>;

    /// `limits`: the driver's checks on the read-only endpoint, from the client's side.
    fn limits(endpoint: Endpoint, part: u32, out: &mut Out) -> Result<(), Fail> {
        use blockproto::{DISCARD, ERASE, ERR_RANGE, ERR_READ_ONLY, FLUSH, READ, TABLE, WRITE};
        let p = Partition::open(endpoint, part).map_err(Fail::Block)?;
        let (n, size) = (p.sectors, p.sector as u32);
        let read = |op: u32, sector: u64, count: u32, offset: u32| {
            let mut payload = [0u8; 16];
            payload[..8].copy_from_slice(&sector.to_le_bytes());
            payload[8..12].copy_from_slice(&count.to_le_bytes());
            payload[12..].copy_from_slice(&offset.to_le_bytes());
            block_call(endpoint, op, &payload, None, &mut []).map(|_| ())
        };
        let plain =
            |op: u32, payload: &[u8]| block_call(endpoint, op, payload, None, &mut []).map(|_| ());
        let window = WINDOW_BYTES as u32;
        let cases: [(&str, Outcome, Outcome); 13] = [
            ("past the end", read(READ, n, 1, 0), Err(ERR_RANGE)),
            ("across the end", read(READ, n - 1, 2, 0), Err(ERR_RANGE)),
            (
                "far past the end",
                read(READ, u64::MAX, 1, 0),
                Err(ERR_RANGE),
            ),
            ("no sectors", read(READ, 0, 0, 0), Err(ERR_RANGE)),
            (
                "misaligned window offset",
                read(READ, 0, 1, 1),
                Err(ERR_RANGE),
            ),
            (
                "past the window",
                read(READ, 0, 2, window - size),
                Err(ERR_RANGE),
            ),
            (
                "larger than the window",
                read(READ, 0, window / size + 1, 0),
                Err(ERR_RANGE),
            ),
            ("write", read(WRITE, 0, 1, 0), Err(ERR_READ_ONLY)),
            ("flush", plain(FLUSH, &[]), Err(ERR_READ_ONLY)),
            ("discard", plain(DISCARD, &[0; 16]), Err(ERR_READ_ONLY)),
            ("erase", plain(ERASE, &n.to_le_bytes()), Err(ERR_DENIED)),
            ("table", plain(TABLE, &[]), Err(ERR_DENIED)),
            ("last sector", read(READ, n - 1, 1, window - size), Ok(())),
        ];
        let mut failed = false;
        for (what, got, want) in cases {
            if got != want {
                failed = true;
                let _ = writeln!(out, "limits: {what}: got {got:?}, want {want:?}");
            }
        }
        if failed {
            return Err(Fail::Text(
                "the driver let through a request it must refuse",
            ));
        }
        let _ = writeln!(out, "limits: partition {part}: all 13 checks pass");
        Ok(())
    }

    /// `fatcheck`: through `block-fat`, change one sector in the middle of the partition, read
    /// it back, restore it and flush; and the requests the endpoint must still refuse. The
    /// partition ends as it was (tests/run.sh compares the disk image).
    fn fat_check(endpoint: Endpoint, part: u32, out: &mut Out) -> Result<(), Fail> {
        use blockproto::{ERASE, ERR_RANGE, FLUSH, READ, TABLE, WRITE};
        let p = Partition::open(endpoint, part).map_err(Fail::Block)?;
        let (n, size) = (p.sectors, p.sector as usize);
        let io = |op: u32, sector: u64, count: u32| {
            let mut payload = [0u8; 16];
            payload[..8].copy_from_slice(&sector.to_le_bytes());
            payload[8..12].copy_from_slice(&count.to_le_bytes());
            block_call(endpoint, op, &payload, None, &mut []).map(|_| ())
        };
        // SAFETY: the window is mapped (16 pages) while `p` lives; the server touches it only
        // during a request.
        let window = unsafe {
            core::slice::from_raw_parts_mut(
                libtoren::window(WINDOW_VA) as *mut u8,
                WINDOW_BYTES as usize,
            )
        };
        let at = n / 2;
        io(READ, at, 1).map_err(Fail::Block)?;
        let original: alloc::vec::Vec<u8> = window[..size].to_vec();
        for b in &mut window[..size] {
            *b = !*b;
        }
        io(WRITE, at, 1).map_err(Fail::Block)?;
        window[..size].fill(0);
        io(READ, at, 1).map_err(Fail::Block)?;
        let changed = window[..size].iter().zip(&original).all(|(&w, &o)| w == !o);
        window[..size].copy_from_slice(&original);
        io(WRITE, at, 1).map_err(Fail::Block)?;
        block_call(endpoint, FLUSH, &[], None, &mut []).map_err(Fail::Block)?;
        window[..size].fill(0);
        io(READ, at, 1).map_err(Fail::Block)?;
        let restored = window[..size] == original[..];
        let plain =
            |op: u32, payload: &[u8]| block_call(endpoint, op, payload, None, &mut []).map(|_| ());
        let cases: [(&str, Outcome, Outcome); 4] = [
            ("write past the end", io(WRITE, n, 1), Err(ERR_RANGE)),
            ("write across the end", io(WRITE, n - 1, 2), Err(ERR_RANGE)),
            ("erase", plain(ERASE, &n.to_le_bytes()), Err(ERR_DENIED)),
            ("table", plain(TABLE, &[]), Err(ERR_DENIED)),
        ];
        let mut failed = !changed || !restored;
        for (what, got, want) in cases {
            if got != want {
                failed = true;
                let _ = writeln!(out, "fatcheck: {what}: got {got:?}, want {want:?}");
            }
        }
        if failed {
            let _ = writeln!(out, "fatcheck: written {changed}, restored {restored}");
            return Err(Fail::Text("the FAT endpoint did not write as it must"));
        }
        let _ = writeln!(
            out,
            "fatcheck: partition {part}: write, read back and restore pass"
        );
        Ok(())
    }

    /// The write endpoint, which the shell passes only with a command that writes.
    fn fat_endpoint() -> Result<Endpoint, Fail> {
        Handle::from_raw(FAT.load(Ordering::Acquire))
            .map(Endpoint)
            .map_err(|_| Fail::Text("no write access to foreign disks here"))
    }

    fn open_writable(endpoint: Endpoint, part: u32) -> Result<WritableVolume<Partition>, Fail> {
        let partition = match Partition::open(endpoint, part) {
            Err(ERR_DENIED) => {
                return Err(Fail::Text(
                    "only FAT and exFAT partitions are written (never Toren's, the EFI system partition, NTFS or ext4)",
                ));
            }
            other => other.map_err(Fail::Block)?,
        };
        // Without a clock the files are dated 1980, where FAT's calendar begins.
        if let Ok(now) = libtoren::unix_time_ns() {
            foreign_fs::set_clock((now / 1_000_000_000) as i64);
        }
        Ok(WritableVolume::open(partition)?)
    }

    /// Close a writable volume after `result`: everything on the disk, and a warning if it
    /// stays marked for a check. Returns the disk on success.
    fn finish<T>(
        volume: WritableVolume<Partition>,
        result: Result<T, FsError>,
        out: &mut Out,
    ) -> Result<(T, Partition), Fail> {
        let closed = volume.close();
        if let Ok((_, true)) | Err(_) = &closed {
            let _ = writeln!(
                out,
                "foreign: a change stopped half-way: the volume stays marked for a check (chkdsk in Windows, fsck.fat in Linux)"
            );
        }
        let value = result?;
        let (disk, _) = closed?;
        Ok((value, disk))
    }

    /// `put`: TFS file `from` written to the FAT partition as the new file `to` (never over
    /// an existing one), then read back through a fresh read-only mount and compared
    /// (CRC-32). If it does not read back the same, it is deleted again.
    fn put(
        fat: Endpoint,
        part: u32,
        tfs: Endpoint,
        from: &str,
        to: &str,
        out: &mut Out,
    ) -> Result<(), Fail> {
        let size = tfs_size(tfs, from)?;
        let mut volume = open_writable(fat, part)?;
        let mut offset = 0u64;
        let mut crc = !0u32;
        let mut tfs_error = None;
        let mut reply = [0u8; MAX_MESSAGE];
        let result = volume.create_file(to, &mut |buf: &mut [u8]| {
            let request = [&offset.to_le_bytes()[..], from.as_bytes()];
            let len = match tfs_call(tfs, tfsproto::READ, &request, &mut reply) {
                Ok(len) => len,
                Err(e) => {
                    tfs_error = Some(e);
                    return Err(FsError::Source);
                }
            };
            let (Some(total), Some(data)) = (u64_at(&reply[..len], 0), reply.get(8..len)) else {
                return Err(FsError::Source);
            };
            // The file changed while it was copied: stop rather than write a mix.
            if total != size || data.len() > buf.len() {
                return Err(FsError::Source);
            }
            buf[..data.len()].copy_from_slice(data);
            crc = crate::gpt::crc32_update(crc, data);
            offset += data.len() as u64;
            Ok(data.len())
        });
        let result = match result {
            Ok(n) if n != size => Err(FsError::Source),
            other => other,
        };
        if let Some(e) = tfs_error {
            let _ = finish(volume, result, out);
            return Err(e);
        }
        let (_, disk) = finish(volume, result, out)?;
        let crc = !crc;
        let mut check = Volume::open(disk)?;
        let back = foreign_crc(&mut check, to, size);
        drop(check);
        if !matches!(back, Ok(c) if c == crc) {
            let removed = open_writable(fat, part).and_then(|mut v| {
                let r = v.remove(to);
                finish(v, r, out).map(|_| ())
            });
            return Err(Fail::Text(if removed.is_ok() {
                "the copy does not read back the same: deleted again"
            } else {
                "the copy does not read back the same, and could not be deleted"
            }));
        }
        let _ = writeln!(
            out,
            "wrote {} ({}, CRC-32 {crc:08x}, read back) to {}",
            Clean(from, false),
            Size(size),
            Clean(to, false)
        );
        Ok(())
    }

    /// The size of TFS file `path` (a read at offset 0 answers it).
    fn tfs_size(tfs: Endpoint, path: &str) -> Result<u64, Fail> {
        let mut reply = [0u8; MAX_MESSAGE];
        let request = [&0u64.to_le_bytes()[..], path.as_bytes()];
        let len = tfs_call(tfs, tfsproto::READ, &request, &mut reply)?;
        u64_at(&reply[..len], 0).ok_or(Fail::Text("malformed reply from the file service"))
    }

    /// The CRC-32 of foreign file `path`, which must be `size` bytes long.
    fn foreign_crc(volume: &mut Volume<Partition>, path: &str, size: u64) -> Result<u32, Fail> {
        if volume.metadata(path)?.size != size {
            return Err(Fail::Text("wrong size"));
        }
        let mut buf = [0u8; 4096];
        let mut crc = !0u32;
        let mut offset = 0u64;
        loop {
            let n = volume.read(path, offset, &mut buf)?;
            if n == 0 {
                break;
            }
            crc = crate::gpt::crc32_update(crc, &buf[..n]);
            offset += n as u64;
        }
        if offset != size {
            return Err(Fail::Text("wrong size"));
        }
        Ok(!crc)
    }

    fn open(endpoint: Endpoint, part: u32) -> Result<Volume<Partition>, Fail> {
        let partition = Partition::open(endpoint, part).map_err(Fail::Block)?;
        Ok(Volume::open(partition)?)
    }

    /// The disk's partitions, with the file system on each.
    fn list(endpoint: Endpoint, out: &mut Out) -> Result<(), Fail> {
        let mut reply = [0u8; MAX_MESSAGE];
        let mut from = 0u32;
        let mut header = true;
        loop {
            let len = block_call(endpoint, DESCRIBE, &from.to_le_bytes(), None, &mut reply)
                .map_err(Fail::Block)?;
            let reply = &reply[..len];
            if len < DESCRIBE_HEADER {
                return Err(Fail::Text("malformed DESCRIBE reply"));
            }
            let sector = u64::from(u32_at(reply, D_SECTOR_SIZE).unwrap_or(512));
            let count = u32_at(reply, D_COUNT).unwrap_or(0) as usize;
            if header {
                header = false;
                let model = ascii(&reply[D_MODEL..D_MODEL + 40]);
                let driver = ascii(&reply[D_DRIVER..D_DRIVER + 12]);
                let size = u64_at(reply, D_SECTORS).unwrap_or(0).saturating_mul(sector);
                let _ = writeln!(
                    out,
                    "Disk: {} ({driver}), {}",
                    if model.is_empty() { "unnamed" } else { model },
                    Size(size)
                );
                if reply[D_TABLE] == TABLE_NONE {
                    let _ = writeln!(out, "  0  whole disk (no partition table)");
                    describe_volume(endpoint, 0, out);
                    return Ok(());
                }
                if reply[D_TABLE] != TABLE_GPT && reply[D_TABLE] != TABLE_MBR {
                    return Err(Fail::Text(
                        "the partition table is damaged: nothing is read",
                    ));
                }
                if reply[D_TABLE] == TABLE_MBR {
                    for (bit, text) in crate::gpt::MBR_PROBLEMS {
                        if reply[D_STATUS] & bit != 0 {
                            let _ = writeln!(out, "  warning: {text}");
                        }
                    }
                }
            }
            if count == 0 || DESCRIBE_HEADER + count * RECORD > len {
                return Ok(());
            }
            for r in reply[DESCRIBE_HEADER..]
                .as_chunks::<RECORD>()
                .0
                .iter()
                .take(count)
            {
                let number = u32_at(r, R_NUMBER).unwrap_or(0);
                let first = u64_at(r, R_FIRST).unwrap_or(0);
                let last = u64_at(r, R_LAST).unwrap_or(0);
                let size = last
                    .saturating_add(1)
                    .saturating_sub(first)
                    .saturating_mul(sector);
                let kind = if reply[D_TABLE] == TABLE_MBR {
                    crate::gpt::mbr_type_name(r[R_MBR_TYPE]).unwrap_or("other")
                } else {
                    let mut guid = [0u8; 16];
                    guid.copy_from_slice(&r[R_TYPE..R_TYPE + 16]);
                    crate::gpt::type_name(&guid).unwrap_or("other")
                };
                let _ = write!(out, "{number:>3}  {:>10}  {kind:<22}", text(Size(size)));
                if reply[D_TABLE] == TABLE_MBR && crate::gpt::mbr_extended(r[R_MBR_TYPE]) {
                    let _ = writeln!(out, "  (holds the logical partitions)");
                } else {
                    describe_volume(endpoint, number, out);
                }
            }
            from = from.saturating_add(count as u32);
        }
    }

    /// The rest of a `list` line: the file system and its label, or why it is not read.
    fn describe_volume(endpoint: Endpoint, number: u32, out: &mut Out) {
        match Partition::open(endpoint, number) {
            Err(ERR_DENIED) => {
                let _ = writeln!(out, "  Toren (not read here)");
            }
            Err(code) => {
                let _ = writeln!(out, "  {}", Fail::Block(code));
            }
            Ok(partition) => match Volume::open(partition) {
                Ok(volume) => {
                    let info = volume.info();
                    let _ = write!(out, "  {}", kind_name(info.kind));
                    if !info.label.is_empty() {
                        let _ = write!(out, " \"{}\"", Clean(&info.label, false));
                    }
                    if info.dirty {
                        let _ = write!(out, " (not cleanly unmounted: may be inconsistent)");
                    }
                    let _ = writeln!(out);
                }
                Err(FsError::UnknownFormat) => {
                    let _ = writeln!(out, "  unknown contents");
                }
                Err(e) => {
                    let _ = writeln!(out, "  {e}");
                }
            },
        }
    }

    fn kind_name(kind: foreign_fs::Kind) -> &'static str {
        use foreign_fs::Kind::*;
        match kind {
            Fat => "FAT",
            ExFat => "exFAT",
            Ext => "ext2/3/4",
            Ntfs => "NTFS",
            BitLocker => "BitLocker",
            Luks => "LUKS",
            Btrfs => "Btrfs",
            Xfs => "XFS",
            Swap => "Linux swap",
        }
    }

    /// `value` as text, so a width in the format string applies to it.
    fn text(value: impl core::fmt::Display) -> String {
        let mut s = String::new();
        let _ = write!(s, "{value}");
        s
    }

    fn ascii(bytes: &[u8]) -> &str {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        core::str::from_utf8(&bytes[..end]).unwrap_or("?").trim()
    }

    fn ls(volume: &mut Volume<Partition>, path: &str, out: &mut Out) -> Result<(), Fail> {
        let entry = volume.metadata(path)?;
        if entry.kind != EntryKind::Directory {
            line(&entry, out);
            return Ok(());
        }
        volume.read_dir(path, &mut |entry| {
            line(&entry, out);
            true
        })?;
        Ok(())
    }

    fn line(entry: &foreign_fs::Entry, out: &mut Out) {
        let mark = match entry.kind {
            EntryKind::Directory => 'd',
            EntryKind::File => '-',
            EntryKind::Symlink => 'l',
            _ => '?',
        };
        let _ = write!(out, "{mark} {:>10}  ", text(Size(entry.size)));
        match entry.modified {
            Some(t) => {
                let _ = write!(out, "{}", Date(t));
            }
            None => {
                let _ = write!(out, "{:16}", "");
            }
        }
        let slash = if entry.kind == EntryKind::Directory {
            "/"
        } else {
            ""
        };
        let _ = writeln!(out, "  {}{slash}", Clean(&entry.name, false));
    }

    fn cat(volume: &mut Volume<Partition>, path: &str, out: &mut Out) -> Result<(), Fail> {
        let entry = volume.metadata(path)?;
        if entry.kind == EntryKind::Directory {
            return Err(Fs(FsError::IsADirectory));
        }
        if entry.size > CAT_MAX {
            return Err(Fail::Text("larger than 4 MiB: use `foreign copy` instead"));
        }
        let mut buf = [0u8; 4096];
        let mut offset = 0u64;
        let mut text = String::new();
        loop {
            let n = volume.read(path, offset, &mut buf)?;
            if n == 0 {
                break;
            }
            offset += n as u64;
            // Whole-file decoding keeps characters cut between pieces intact.
            text.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let _ = write!(out, "{}", Clean(&text, true));
        if !text.ends_with('\n') && !text.is_empty() {
            let _ = writeln!(out);
        }
        Ok(())
    }

    use Fail::Fs;

    /// Copy file `from` into TFS at `to`: written under a temporary name, read back and
    /// compared (CRC-32), then renamed over `to` in one transaction, so `to` is either the old
    /// file or the whole, checked new one.
    fn copy(
        volume: &mut Volume<Partition>,
        from: &str,
        tfs: Endpoint,
        to: &str,
        out: &mut Out,
    ) -> Result<(), Fail> {
        let entry = volume.metadata(from)?;
        if entry.kind != EntryKind::File {
            return Err(Fail::Text("only files can be copied"));
        }
        let mut temp = String::new();
        let _ = write!(temp, "{to}.fsread-part");
        let result = write_file(volume, from, tfs, &temp, entry.size).and_then(|crc| {
            // What TFS holds must be what the foreign disk gave.
            if tfs_crc(tfs, &temp, entry.size)? != crc {
                return Err(Fail::Text("the copy does not read back the same: not kept"));
            }
            rename(tfs, &temp, to).map(|()| crc)
        });
        let crc = match result {
            Ok(crc) => crc,
            Err(e) => {
                let _ = tfs_call(tfs, tfsproto::REMOVE, &[temp.as_bytes()], &mut []);
                return Err(e);
            }
        };
        let _ = writeln!(
            out,
            "copied {} ({}, CRC-32 {crc:08x}, read back) to {}",
            Clean(from, false),
            Size(entry.size),
            Clean(to, false)
        );
        Ok(())
    }

    /// Write file `from` to TFS file `to` (created or emptied first); its CRC-32.
    fn write_file(
        volume: &mut Volume<Partition>,
        from: &str,
        tfs: Endpoint,
        to: &str,
        size: u64,
    ) -> Result<u32, Fail> {
        let path = to.as_bytes();
        let path_len = u16::try_from(path.len()).map_err(|_| Fail::Text("path too long"))?;
        let room = (MAX_MESSAGE - HEADER_SIZE)
            .checked_sub(10 + path.len())
            .filter(|&r| r > 0)
            .ok_or(Fail::Text("path too long"))?
            .min(COPY_PIECE);
        let mut buf = [0u8; COPY_PIECE];
        let mut offset = 0u64;
        let mut crc = !0u32;
        loop {
            let n = volume.read(from, offset, &mut buf[..room])?;
            crc = crate::gpt::crc32_update(crc, &buf[..n]);
            // Offset 0 creates (or empties) the file, also for an empty one.
            if n > 0 || offset == 0 {
                let piece = [
                    &offset.to_le_bytes()[..],
                    &path_len.to_le_bytes(),
                    path,
                    &buf[..n],
                ];
                tfs_call(tfs, tfsproto::WRITE, &piece, &mut [])?;
            }
            if n == 0 {
                break;
            }
            offset += n as u64;
        }
        if offset != size {
            return Err(Fail::Fs(FsError::Corrupt));
        }
        Ok(!crc)
    }

    /// The CRC-32 of TFS file `path`, which must be `size` bytes long.
    fn tfs_crc(tfs: Endpoint, path: &str, size: u64) -> Result<u32, Fail> {
        const WRONG: Fail = Fail::Text("the copy has the wrong size: not kept");
        let mut reply = [0u8; MAX_MESSAGE];
        let mut crc = !0u32;
        let mut offset = 0u64;
        loop {
            let request = [&offset.to_le_bytes()[..], path.as_bytes()];
            let len = tfs_call(tfs, tfsproto::READ, &request, &mut reply)?;
            let (Some(total), Some(data)) = (u64_at(&reply[..len], 0), reply.get(8..len)) else {
                return Err(Fail::Text("malformed reply from the file service"));
            };
            if total != size {
                return Err(WRONG);
            }
            if data.is_empty() {
                break;
            }
            crc = crate::gpt::crc32_update(crc, data);
            offset += data.len() as u64;
        }
        if offset != size {
            return Err(WRONG);
        }
        Ok(!crc)
    }

    fn rename(tfs: Endpoint, from: &str, to: &str) -> Result<(), Fail> {
        let len = u16::try_from(from.len()).map_err(|_| Fail::Text("path too long"))?;
        let request = [&len.to_le_bytes()[..], from.as_bytes(), to.as_bytes()];
        tfs_call(tfs, tfsproto::RENAME, &request, &mut []).map(|_| ())
    }

    /// One file service request; the reply payload into `out` (its length returned).
    fn tfs_call(tfs: Endpoint, op: u32, parts: &[&[u8]], out: &mut [u8]) -> Result<usize, Fail> {
        let mut buf = [0u8; MAX_MESSAGE];
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let size = tfsproto::encode(&mut buf, op, len).map_err(|_| Fail::Text("path too long"))?;
        let mut at = HEADER_SIZE;
        for p in parts {
            buf[at..at + p.len()].copy_from_slice(p);
            at += p.len();
        }
        let mut message = Message::new(&mut buf).map_err(|_| Fail::Text("IPC"))?;
        message.set_len(size).map_err(|_| Fail::Text("IPC"))?;
        tfs.call(&mut message, deadline())
            .map_err(|_| Fail::Text("the file service did not answer"))?;
        for handle in message.caps() {
            let _ = handle.close();
        }
        let packet = tfsproto::decode(message.bytes()).map_err(|_| Fail::Text("IPC"))?;
        match packet.op {
            tfsproto::FAILURE => Err(Fail::Tfs(u32_at(packet.payload, 0).unwrap_or(0))),
            o if o == op && packet.payload.len() <= out.len() => {
                out[..packet.payload.len()].copy_from_slice(packet.payload);
                Ok(packet.payload.len())
            }
            _ => Err(Fail::Text("malformed reply from the file service")),
        }
    }
}
