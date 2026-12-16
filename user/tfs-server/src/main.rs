// SPDX-License-Identifier: MIT OR Apache-2.0
//! `tfs-server`: the TFS file service. Owns one TFS pool and serves it over the endpoint `tfs`
//! (protocol in `../tfs-protocol.rs`). The kernel starts it at boot and keeps the only send
//! capability; the shell's file commands reach it through `tfs-client`.
//!
//! Where the pool lives: with a `block` capability (a disk driver's block service,
//! `../block-protocol.rs`) the pool on that disk is mounted, or a blank or scratch disk is
//! formatted ([`service::classify`]) if the driver marks it as a virtual test disk
//! (`FLAG_AUTO_FORMAT`, virtio-blk only); any other disk is left alone. Without a disk, or when
//! the disk cannot be used, the pool is in RAM, and the console says so.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

#[cfg(not(target_os = "none"))]
extern crate std;

#[cfg(not(target_os = "none"))]
fn main() {}

#[path = "../../tfs-protocol.rs"]
#[allow(dead_code)] // shared with the client
mod protocol;

#[cfg(any(test, target_os = "none"))]
#[path = "../../block-protocol.rs"]
#[allow(dead_code)] // shared with the drivers
mod blockproto;

#[cfg(target_os = "none")]
mod block;
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // only the host tests use it there
mod service;

#[cfg(target_os = "none")]
mod heap;

#[cfg(all(test, not(target_os = "none")))]
mod peak;

#[cfg(target_os = "none")]
mod target {
    use crate::block::BlockClient;
    use crate::protocol::{self, ERR_MALFORMED, FAILURE};
    use crate::service::{DiskKind, POOL_BLOCKS, Service, classify};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, clock_get, debug_write, exit,
        startup::Startup,
        wire::{HEADER_SIZE, MAX_MESSAGE},
    };
    use tfs::dev::{BlockDevice, IoError, MemDevice};

    libtoren::entry!(run);

    /// The serving thread's stack. TFS keeps block buffers on the stack; the startup stack
    /// (16 KiB, docs/ABI.md) is too small for it. One unmapped guard page lies below.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 256 * 1024;

    fn run(start: Startup<'_>) -> u32 {
        let Some(endpoint) = start.capability("tfs") else {
            let _ = debug_write("tfs-server: FAIL missing endpoint\n");
            return 1;
        };
        let block = start.capability("block").map_or(0, |h| u64::from(h.raw()));
        if crate::heap::init().is_err() {
            let _ = debug_write("tfs-server: FAIL no memory for the heap\n");
            return 1;
        }
        // SAFETY: the range is reserved for this stack and owned by the new thread only.
        let started = unsafe {
            libtoren::mem_map(STACK_BASE, STACK_SIZE, crate::heap::MAP_WRITE).and_then(|_| {
                libtoren::thread_create(
                    serve_start as *const () as u64,
                    STACK_BASE + STACK_SIZE,
                    u64::from(endpoint.raw()) | (block << 32),
                )
            })
        };
        if started.is_err() {
            let _ = debug_write("tfs-server: FAIL no serving thread\n");
            return 1;
        }
        // The serving thread keeps the process alive.
        libtoren::thread_exit()
    }

    // Entered on a 16-aligned stack with no return address: align for the System V call.
    core::arch::global_asm!(
        ".global tfs_serve_start",
        "tfs_serve_start:",
        "and rsp, -16",
        "call {main}",
        "ud2",
        main = sym serve_main,
    );
    unsafe extern "C" {
        #[link_name = "tfs_serve_start"]
        fn serve_start();
    }

    /// `arg`: the `tfs` endpoint's handle, and the `block` handle (0: none) in the high half.
    extern "C" fn serve_main(arg: u64) -> ! {
        let block = Handle::from_raw((arg >> 32) as u32).ok();
        let served =
            Handle::from_raw(arg as u32).and_then(|h| serve(Endpoint(h), open_pool(block), block));
        let code = match served {
            Ok(()) => 0,
            Err(_) => {
                let _ = debug_write("tfs-server: FAIL\n");
                1
            }
        };
        exit(code)
    }

    /// The pool's device: one type for both, so TFS is compiled once.
    enum Device {
        Ram(MemDevice),
        Disk(BlockClient),
    }

    impl BlockDevice for Device {
        fn block_count(&self) -> u64 {
            match self {
                Device::Ram(d) => d.block_count(),
                Device::Disk(d) => d.block_count(),
            }
        }
        fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.read(block, buf),
                Device::Disk(d) => d.read(block, buf),
            }
        }
        fn write(&mut self, block: u64, buf: &[u8]) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.write(block, buf),
                Device::Disk(d) => d.write(block, buf),
            }
        }
        fn flush(&mut self) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.flush(),
                Device::Disk(d) => d.flush(),
            }
        }
        fn discard(&mut self, block: u64, count: u64) -> Result<(), IoError> {
            match self {
                Device::Ram(d) => d.discard(block, count),
                Device::Disk(d) => d.discard(block, count),
            }
        }
    }

    /// The pool on the disk behind `block`, or `None` (with a console line saying why) when
    /// there is no disk or it may not or cannot be used.
    fn open_disk(block: Handle) -> Option<Service<Device>> {
        let say = |text: &str| {
            let _ = debug_write(text);
        };
        let mut disk = match BlockClient::open(block) {
            Ok(disk) => disk,
            Err(why) => {
                say("tfs-server: WARNING disk unavailable: ");
                say(why);
                say("\n");
                return None;
            }
        };
        let now = clock_get().unwrap_or(0);
        let disk_is_test = disk.auto_format();
        let kind = match classify(&mut disk) {
            Ok(kind) => kind,
            Err(_) => {
                say("tfs-server: WARNING disk read failed\n");
                return None;
            }
        };
        match kind {
            DiskKind::Tfs => match Service::mount(Device::Disk(disk), now) {
                Ok(service) => {
                    say("tfs-server: mounted TFS volume 'home' from disk\n");
                    if !disk_is_test {
                        // Every pool is unencrypted until 0.6 (docs/INSTALLER.md).
                        say(
                            "tfs-server: WARNING this disk is NOT encrypted (test install): \
                             anyone with the disk can read it\n",
                        );
                    }
                    Some(service)
                }
                Err(_) => {
                    say(
                        "tfs-server: WARNING the TFS pool on the disk could not be mounted; \
                         it is left untouched\n",
                    );
                    None
                }
            },
            DiskKind::Blank | DiskKind::Scratch if !disk.auto_format() => {
                say(
                    "tfs-server: WARNING the disk looks empty, but Toren never formats a real \
                     disk on its own (only the installer, after confirmation): not using it\n",
                );
                None
            }
            DiskKind::Blank | DiskKind::Scratch if disk.read_only() => {
                say("tfs-server: WARNING the disk is empty but read-only\n");
                None
            }
            DiskKind::Blank | DiskKind::Scratch => {
                say(if kind == DiskKind::Blank {
                    "tfs-server: the disk is empty: formatting it as a new TFS pool\n"
                } else {
                    "tfs-server: the disk is marked as a Toren scratch disk: formatting it as a new TFS pool\n"
                });
                match Service::create(Device::Disk(disk), seed(), now) {
                    Ok(service) => {
                        say("tfs-server: TFS volume 'home' created on disk\n");
                        Some(service)
                    }
                    Err(_) => {
                        say("tfs-server: WARNING formatting the disk failed\n");
                        None
                    }
                }
            }
            DiskKind::Other => {
                say(
                    "tfs-server: WARNING the disk holds other data (a partition table or \
                     file system): not using it\n",
                );
                None
            }
        }
    }

    fn open_pool(block: Option<Handle>) -> Option<Service<Device>> {
        let disk = block.and_then(open_disk);
        if disk.is_some() {
            return disk;
        }
        if block.is_some() {
            let _ =
                debug_write("tfs-server: WARNING files are kept in RAM and are lost at restart\n");
        }
        Service::create(
            Device::Ram(MemDevice::new(POOL_BLOCKS)),
            seed(),
            clock_get().unwrap_or(0),
        )
        .ok()
    }

    /// The pool and volume UUIDs and the directory-hash salt. RDRAND where the CPU has it,
    /// mixed with the clock; not yet the kernel key source a sealed pool will need (TODO(TFS-026), #284).
    fn seed() -> [u8; 32] {
        let mut x = clock_get().unwrap_or(0) ^ unsafe { core::arch::x86_64::_rdtsc() };
        let mut out = [0; 32];
        for chunk in out.chunks_mut(8) {
            // splitmix64
            x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            chunk.copy_from_slice(&(z ^ (z >> 31) ^ rdrand()).to_le_bytes());
        }
        out
    }

    /// One RDRAND value, or 0 without RDRAND or when it fails 10 times.
    fn rdrand() -> u64 {
        if core::arch::x86_64::__cpuid(1).ecx & (1 << 30) == 0 {
            return 0;
        }
        let mut value = 0;
        for _ in 0..10 {
            // SAFETY: the CPU has RDRAND (checked above).
            if unsafe { core::arch::x86_64::_rdrand64_step(&mut value) } == 1 {
                return value;
            }
        }
        0
    }

    /// `DISKS`: the driver's `DESCRIBE` reply for `lsblk`.
    fn disks(block: Option<Handle>, payload: &[u8], out: &mut [u8]) -> (u32, usize) {
        let failure = |out: &mut [u8], code: u32| {
            if out.len() < 4 {
                return (FAILURE, 0);
            }
            out[..4].copy_from_slice(&code.to_le_bytes());
            (FAILURE, 4)
        };
        let (Some(block), Ok(from)) = (block, <[u8; 4]>::try_from(payload)) else {
            return failure(
                out,
                if block.is_none() {
                    protocol::ERR_NO_DISK
                } else {
                    ERR_MALFORMED
                },
            );
        };
        match crate::block::describe(block, u32::from_le_bytes(from), out) {
            Ok(len) => (protocol::DISKS, len),
            Err(_) => failure(out, protocol::ERR_DISK),
        }
    }

    fn serve(
        endpoint: Endpoint,
        service: Option<Service<Device>>,
        block: Option<Handle>,
    ) -> Result<(), Error> {
        let now = || clock_get().unwrap_or(0);
        let Some(mut service) = service else {
            let _ = debug_write("tfs-server: FAIL could not create the RAM pool\n");
            return Err(Error::NoMemory);
        };
        // The pool is set up before the first request is received, so the lines above come
        // before any client's output. Silent from here on: a line could land inside a captured
        // `ls --json`.
        let mut request = [0; MAX_MESSAGE];
        let mut reply = [0; MAX_MESSAGE];
        loop {
            let mut message = Message::new(&mut request)?;
            let mut token = endpoint.recv(&mut message, Deadline::Never)?;
            let mut has_caps = false;
            for handle in message.caps() {
                has_caps = true;
                let _ = handle.close();
            }
            let capacity = token.capacity().max(HEADER_SIZE);
            let out = &mut reply[HEADER_SIZE..capacity];
            let (op, len) = match protocol::decode(message.bytes()) {
                Ok(p) if !has_caps && p.op == protocol::DISKS => disks(block, p.payload, out),
                Ok(p) if !has_caps => service.handle(p.op, p.payload, out, now()),
                _ if out.len() >= 4 => {
                    out[..4].copy_from_slice(&ERR_MALFORMED.to_le_bytes());
                    (FAILURE, 4)
                }
                _ => (FAILURE, 0),
            };
            let mut answer = Message::new(&mut reply)?;
            if HEADER_SIZE + len <= token.capacity() {
                let size = protocol::encode(answer.buffer_mut(), op, len)
                    .map_err(|_| Error::InvalidArgument)?;
                answer.set_len(size)?;
            }
            match token.reply(answer) {
                Ok(()) | Err(Error::PeerDead) => {}
                Err(error) => return Err(error),
            }
        }
    }
}
