// SPDX-License-Identifier: MIT OR Apache-2.0

//! The graphics card as programs see it: `/dev/dri/renderD128`, a card of Linux's `virtio_gpu` driver. Mesa's driver for it (Venus)
//! sends Vulkan's commands to a renderer elsewhere (ADR-0071). Only what that driver and libdrm ask for is here.
//!
//! The memory that a program shares with the card is a file in memory, which is also what it gets as a `dma-buf`. The card has no
//! sync objects: Mesa then makes its own from `sync_file` descriptors, of which each says when some commands have been carried out.
//!
//! A `dma-buf` has nothing here that its readers have to wait for. Who gives it a `sync_file`, as Mesa does with a picture that it
//! is about to show, waits for that at once. So whoever gets the memory after that finds what the card has written.

use crate::calls::{Reply, int};
use crate::files::{Object, Open};
use crate::memory::{Place, SharedFile, check_user};
use crate::shared::{CARD_STEP, is_in_memory};
use crate::{
    Clock, Counter, Errno, Files, Host, HostError, Node, Pipes, Process, Protection, Source,
};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The host's name for an open card.
pub type Card = u64;

/// Who uses the card's memory at the other end. The renderer cannot do both with one piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The renderer itself: rings with commands, and its answers.
    Renderer,
    /// Vulkan, as the memory of a device.
    Vulkan,
}

/// The part of the host that has the graphics card. Its memory comes in multiples of [`CARD_STEP`], and has numbers for the program,
/// which are never 0.
pub trait Cards {
    /// `NotFound` if there is no card. Held once.
    fn open_card(&mut self) -> Result<Card, HostError>;
    fn hold_card(&mut self, card: Card);
    /// All memory that nobody else has goes with the last one.
    fn release_card(&mut self, card: Card);
    /// What the renderer can do: Venus's `struct virgl_renderer_capset_venus`.
    fn capset(&mut self, card: Card) -> Result<Vec<u8>, HostError>;
    /// New memory, all zeros.
    fn create_blob(&mut self, card: Card, size: u64, reader: Reader) -> Result<u32, HostError>;
    /// The file is memory of this card or of another open one, else `NotSupported`. It gets the number that it has, if it has one.
    fn import_blob(&mut self, card: Card, file: Node) -> Result<u32, HostError>;
    /// The file that this memory is, the renderer's number for it, and its size.
    fn blob(&mut self, card: Card, blob: u32) -> Result<(Node, u32, u64), HostError>;
    fn close_blob(&mut self, card: Card, blob: u32) -> Result<(), HostError>;
    /// Returns, if the program wants a fence, a counter that is not 0 any more when the commands have been carried out, held
    /// once. `Busy`: again a little later.
    fn submit(
        &mut self,
        card: Card,
        timeline: u32,
        commands: &[u8],
        fence: bool,
    ) -> Result<Option<Counter>, HostError>;
}

/// The device number of `/dev/dri/renderD128`.
pub(crate) const DEVICE: u64 = 226 << 8 | 128;

/// The letter of all calls to graphics cards, in an `ioctl` number.
const LETTER: u32 = b'd' as u32;
// Their numbers. The driver's own begin with 0x40.
const VERSION: u32 = 0x00;
const GEM_CLOSE: u32 = 0x09;
const GET_CAP: u32 = 0x0c;
const HANDLE_TO_FD: u32 = 0x2d;
const FD_TO_HANDLE: u32 = 0x2e;
const MAP: u32 = 0x41;
const EXECBUFFER: u32 = 0x42;
const GETPARAM: u32 = 0x43;
const RESOURCE_INFO: u32 = 0x45;
const GET_CAPS: u32 = 0x49;
const CREATE_BLOB: u32 = 0x4a;
const CONTEXT_INIT: u32 = 0x4b;

/// The largest structure of these.
const MOST: usize = 64;

/// `DRM_CAP_PRIME`: memory can be passed on and taken.
const CAP_PRIME: u64 = 5;
const PRIME_BOTH: u64 = 3;

/// `VIRTGPU_PARAM_*` and what the card says about each. Memory that the program reaches is the program's own ("guest
/// VRAM", which [`Process::get_capset`] says). Mesa asks for the last one only if the card has "host visible" memory.
const PARAMETERS: [(u64, u32); 9] = [
    (1, 1),                // 3D_FEATURES
    (2, 1),                // CAPSET_QUERY_FIX
    (3, 1),                // RESOURCE_BLOB
    (4, 1),                // HOST_VISIBLE
    (5, 0),                // CROSS_DEVICE
    (6, 1),                // CONTEXT_INIT
    (7, 1 << VENUS),       // SUPPORTED_CAPSET_IDs
    (8, 0),                // EXPLICIT_DEBUG_NAME
    (9, CARD_STEP as u32), // BLOB_ALIGNMENT
];

/// `VIRTGPU_DRM_CAPSET_VENUS`.
const VENUS: u32 = 4;
/// Where its `use_guest_vram` is.
const GUEST_VRAM: usize = 156;
const PARAM_CAPSET_ID: u64 = 1;
const PARAM_NUM_RINGS: u64 = 2;
const PARAM_POLL_RINGS: u64 = 3;
const MAX_RINGS: u64 = 64;
const MAX_PARAMS: u32 = 16;

const EXECBUF_FENCE_FD_OUT: u32 = 2;
const EXECBUF_RING_IDX: u32 = 4;
/// `VIRTGPU_BLOB_MEM_HOST3D`.
const HOST3D: u32 = 2;
/// The most commands in one call. Venus sends 256 bytes at most, and the rest in memory.
const MAX_COMMANDS: u32 = 3072;

/// Where a piece of memory is in the "file" that the card is for `mmap`: its number, times this. No piece is longer.
const PLACE: u32 = 40;

/// How long to wait when the card has too much to do, in nanoseconds.
const PAUSE: u64 = 500_000;

/// The letter of the calls to a `dma-buf`, their numbers, and what they can name: reading, writing or both.
const MEMORY_LETTER: u32 = b'b' as u32;
const MEMORY_SYNC: u32 = 0;
const EXPORT_SYNC_FILE: u32 = 2;
const IMPORT_SYNC_FILE: u32 = 3;
const BOTH_WAYS: u32 = 3;
/// `DMA_BUF_SYNC_END`: the program has touched the memory, not that it will.
const SYNC_END: u32 = 4;

/// The letter of the calls to a `sync_file`, and the number of the one that is here (`struct sync_file_info`, 56 bytes).
const FENCE_LETTER: u32 = b'>' as u32;
const FENCE_INFO: u32 = 4;

/// The driver's name, date and description.
const NAMES: [&[u8]; 3] = [b"virtio_gpu", b"0", b"virtio GPU"];

/// The fields of a structure of the program's.
struct Fields([u8; MOST]);

impl Fields {
    fn u32(&self, at: usize) -> u32 {
        let bytes = self.0.get(at..).and_then(|rest| rest.first_chunk());
        bytes.map_or(0, |bytes| u32::from_le_bytes(*bytes))
    }

    fn u64(&self, at: usize) -> u64 {
        let bytes = self.0.get(at..).and_then(|rest| rest.first_chunk());
        bytes.map_or(0, |bytes| u64::from_le_bytes(*bytes))
    }

    fn set(&mut self, at: usize, value: &[u8]) {
        let to = self.0.iter_mut().skip(at);
        to.zip(value).for_each(|(to, from)| *to = *from);
    }
}

impl Process {
    /// `card_ioctl` for the graphics card `card`.
    pub(crate) fn card_ioctl(
        &mut self,
        host: &mut impl Host,
        card: Card,
        request: u32,
        arg: u64,
    ) -> Reply {
        if request >> 8 & 0xff != LETTER {
            return Err(Errno::ENOTTY);
        }
        // Newer and older programs have longer and shorter structures: what is not there is 0, as on Linux.
        let size = (request >> 16 & 0x3fff) as usize;
        let mut fields = Fields([0; MOST]);
        let known = fields.0.get_mut(..size.min(MOST)).unwrap_or_default();
        self.memory.read(host, arg, known)?;
        self.card_call(host, card, request & 0xff, &mut fields)?;
        let known = fields.0.get(..size.min(MOST)).unwrap_or_default();
        // Only those that the call writes to (`_IOC_READ`).
        if request >> 31 != 0 {
            self.memory.write(host, arg, known)?;
        }
        Ok(0)
    }

    /// `ioctl` for memory that can be a `dma-buf`. Linux takes these calls only for memory of a card; other memory has nothing to
    /// wait for either.
    pub(crate) fn shared_memory_ioctl(
        &mut self,
        host: &mut impl Host,
        request: u32,
        arg: u64,
    ) -> Reply {
        if request >> 8 & 0xff != MEMORY_LETTER || request >> 16 & 0x3fff != 8 {
            return Err(Errno::ENOTTY);
        }
        let fd_at = arg.wrapping_add(4);
        let flags = u32::from_le_bytes(self.get(host, arg)?);
        let fd = u32::from_le_bytes(self.get(host, fd_at)?);
        let is_known = flags & !BOTH_WAYS == 0 && flags != 0;
        match request & 0xff {
            // The card and the program see each other's writes without help.
            MEMORY_SYNC if flags & !(BOTH_WAYS | SYNC_END) == 0 && flags & BOTH_WAYS != 0 => {}
            EXPORT_SYNC_FILE if is_known => {
                self.files.check_room(1, self.open_files())?;
                let over = host.pipes().create_counter(1)?;
                let new = self.open_new(host, Object::Fence(over), raw::O_CLOEXEC, false)?;
                self.memory.write(host, fd_at, &int(new).to_le_bytes())?;
            }
            IMPORT_SYNC_FILE if is_known => {
                let Object::Fence(counter) = self.files.get(fd.into())?.object else {
                    return Err(Errno::EINVAL);
                };
                loop {
                    let state = host.pipes().counter(counter);
                    if state.value > 0 {
                        break;
                    }
                    self.wait(
                        host,
                        &[Source::CounterChanged(counter, state.changes)],
                        u64::MAX,
                    )?;
                }
            }
            MEMORY_SYNC | EXPORT_SYNC_FILE | IMPORT_SYNC_FILE => return Err(Errno::EINVAL),
            _ => return Err(Errno::ENOTTY),
        }
        Ok(0)
    }

    /// `ioctl` for a `sync_file`: whether it is over. It consists of one thing that the card does, and there is no way to join two.
    pub(crate) fn fence_ioctl(
        &mut self,
        host: &mut impl Host,
        counter: Counter,
        request: u32,
        arg: u64,
    ) -> Reply {
        if request & 0x3fff_ffff != 56 << 16 | FENCE_LETTER << 8 | FENCE_INFO {
            return Err(Errno::ENOTTY);
        }
        let mut fields = Fields([0; MOST]);
        let known = fields.0.get_mut(..56).unwrap_or_default();
        self.memory.read(host, arg, known)?;
        let (flags, room, padding) = (fields.u32(36), fields.u32(40), fields.u32(44));
        if flags != 0 || padding != 0 {
            return Err(Errno::EINVAL);
        }
        let is_over = u32::from(host.pipes().counter(counter).value > 0).to_le_bytes();
        let [driver, ..] = NAMES;
        if room > 0 {
            // `struct sync_fence_info`: two names, and from byte 64 on what is known of it. The time is not kept.
            let mut part = [0; 80];
            let names = [driver, driver].into_iter();
            for (name, to) in names.zip(part.chunks_mut(32)) {
                to.iter_mut().zip(name).for_each(|(to, from)| *to = *from);
            }
            let to = part.iter_mut().skip(64);
            to.zip(is_over).for_each(|(to, from)| *to = from);
            self.memory.write(host, fields.u64(48), &part)?;
        }
        fields.set(0, &[0; 32]);
        fields.set(0, driver);
        fields.set(32, &is_over);
        fields.set(40, &1u32.to_le_bytes());
        let known = fields.0.get(..56).unwrap_or_default();
        self.memory.write(host, arg, known)?;
        Ok(0)
    }

    fn card_call(
        &mut self,
        host: &mut impl Host,
        card: Card,
        number: u32,
        fields: &mut Fields,
    ) -> Result<(), Errno> {
        match number {
            VERSION => {
                fields.set(0, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
                for ((at, place), name) in [(16, 24), (32, 40), (48, 56)].into_iter().zip(NAMES) {
                    let (room, to) = (fields.u64(at), fields.u64(place));
                    let some = name.get(..room.min(name.len() as u64) as usize);
                    if to != 0 {
                        self.memory.write(host, to, some.unwrap_or_default())?;
                    }
                    fields.set(at, &(name.len() as u64).to_le_bytes());
                }
            }
            GET_CAP => {
                // Also that there are no sync objects.
                let value = if fields.u64(0) == CAP_PRIME {
                    PRIME_BOTH
                } else {
                    0
                };
                fields.set(8, &value.to_le_bytes());
            }
            GETPARAM => {
                let found = PARAMETERS.iter().find(|(name, _)| *name == fields.u64(0));
                let (_, value) = found.ok_or(Errno::EINVAL)?;
                self.memory
                    .write(host, fields.u64(8), &value.to_le_bytes())?;
            }
            GET_CAPS => self.get_capset(host, card, fields)?,
            CONTEXT_INIT => self.check_context(host, fields)?,
            CREATE_BLOB => self.create_blob(host, card, fields)?,
            RESOURCE_INFO => {
                let (_, area, size) = cards(host)?.blob(card, fields.u32(0))?;
                fields.set(4, &area.to_le_bytes());
                fields.set(8, &u32::try_from(size).unwrap_or(u32::MAX).to_le_bytes());
                fields.set(12, &HOST3D.to_le_bytes());
            }
            MAP => {
                let blob = fields.u32(8);
                cards(host)?.blob(card, blob)?;
                fields.set(0, &(u64::from(blob) << PLACE).to_le_bytes());
            }
            GEM_CLOSE => match cards(host)?.close_blob(card, fields.u32(0)) {
                Err(HostError::NotFound) => return Err(Errno::EINVAL),
                closed => closed?,
            },
            HANDLE_TO_FD => {
                let flags = fields.u32(4);
                if flags & !(raw::O_CLOEXEC | raw::O_RDWR) != 0 {
                    return Err(Errno::EINVAL);
                }
                let (file, _, _) = cards(host)?.blob(card, fields.u32(0))?;
                let fd = self.open_new(host, Object::File(file), flags, true)?;
                fields.set(8, &int(fd).to_le_bytes());
            }
            FD_TO_HANDLE => {
                let file = match self.files.get(fields.u32(8).into())?.object {
                    Object::File(file) if is_in_memory(file) => file,
                    _ => return Err(Errno::EINVAL),
                };
                let blob = match cards(host)?.import_blob(card, file) {
                    Err(HostError::NotSupported) => return Err(Errno::EINVAL),
                    blob => blob?,
                };
                fields.set(0, &blob.to_le_bytes());
            }
            EXECBUFFER => self.execute(host, card, fields)?,
            _ => return Err(Errno::EINVAL),
        }
        Ok(())
    }

    fn get_capset(
        &mut self,
        host: &mut impl Host,
        card: Card,
        fields: &Fields,
    ) -> Result<(), Errno> {
        if fields.u32(0) != VENUS || fields.u32(4) != 0 {
            return Err(Errno::EINVAL);
        }
        let mut capset = cards(host)?.capset(card)?;
        // The program's side makes the memory that both reach, whatever the renderer would do elsewhere.
        if let Some(flag) = capset.get_mut(GUEST_VRAM..GUEST_VRAM + 4) {
            flag.copy_from_slice(&1u32.to_le_bytes());
        }
        capset.truncate(fields.u32(16) as usize);
        self.memory.write(host, fields.u64(8), &capset)
    }

    /// Every open card has a context for Venus already, so there is nothing to make.
    fn check_context(&self, host: &mut impl Host, fields: &Fields) -> Result<(), Errno> {
        let (count, mut at) = (fields.u32(0), fields.u64(8));
        if count > MAX_PARAMS {
            return Err(Errno::EINVAL);
        }
        for _ in 0..count {
            let name = u64::from_le_bytes(self.get(host, at)?);
            let value_at = at.checked_add(8).ok_or(Errno::EFAULT)?;
            let value = u64::from_le_bytes(self.get(host, value_at)?);
            let fits = match name {
                PARAM_CAPSET_ID => value == u64::from(VENUS),
                PARAM_NUM_RINGS => value <= MAX_RINGS,
                // Nobody reads events from the card.
                PARAM_POLL_RINGS => value == 0,
                _ => false,
            };
            if !fits {
                return Err(Errno::EINVAL);
            }
            at = at.checked_add(16).ok_or(Errno::EFAULT)?;
        }
        Ok(())
    }

    fn create_blob(
        &mut self,
        host: &mut impl Host,
        card: Card,
        fields: &mut Fields,
    ) -> Result<(), Errno> {
        let size = fields.u64(16);
        let fits = size != 0 && size >> PLACE == 0 && size.is_multiple_of(CARD_STEP);
        if fields.u32(0) != HOST3D || !fits {
            return Err(Errno::EINVAL);
        }
        if fields.u32(28) != 0 {
            let commands = self.commands(host, fields.u64(32), fields.u32(28))?;
            self.submit(host, card, 0, &commands, false)?;
        }
        // As in the renderer: what is not some memory of Vulkan's, with its name there, is for the renderer itself.
        let reader = if fields.u64(40) == 0 {
            Reader::Renderer
        } else {
            Reader::Vulkan
        };
        let blob = cards(host)?.create_blob(card, size, reader)?;
        let (_, area, _) = cards(host)?.blob(card, blob)?;
        fields.set(8, &blob.to_le_bytes());
        fields.set(12, &area.to_le_bytes());
        Ok(())
    }

    fn commands(&self, host: &mut impl Host, at: u64, len: u32) -> Result<Vec<u8>, Errno> {
        if len > MAX_COMMANDS || !len.is_multiple_of(4) {
            return Err(Errno::EINVAL);
        }
        check_user(at, len.into())?;
        let mut commands = alloc::vec![0; len as usize];
        self.memory.read(host, at, &mut commands)?;
        Ok(commands)
    }

    fn execute(
        &mut self,
        host: &mut impl Host,
        card: Card,
        fields: &mut Fields,
    ) -> Result<(), Errno> {
        let flags = fields.u32(0);
        let has_sync_objects = fields.u32(40) != 0 || fields.u32(44) != 0;
        if flags & !(EXECBUF_FENCE_FD_OUT | EXECBUF_RING_IDX) != 0 || has_sync_objects {
            return Err(Errno::EINVAL);
        }
        let timeline = if flags & EXECBUF_RING_IDX != 0 {
            fields.u32(32)
        } else {
            0
        };
        let commands = self.commands(host, fields.u64(8), fields.u32(4))?;
        let fence = flags & EXECBUF_FENCE_FD_OUT != 0;
        if fence {
            // The commands cannot be called back when there is no room for the descriptor.
            self.files.check_room(1, self.open_files())?;
        }
        if let Some(counter) = self.submit(host, card, timeline, &commands, fence)? {
            let fd = self.open_new(host, Object::Fence(counter), raw::O_CLOEXEC, false)?;
            fields.set(28, &int(fd).to_le_bytes());
        }
        Ok(())
    }

    fn submit(
        &mut self,
        host: &mut impl Host,
        card: Card,
        timeline: u32,
        commands: &[u8],
        fence: bool,
    ) -> Result<Option<Counter>, Errno> {
        loop {
            match cards(host)?.submit(card, timeline, commands, fence) {
                Err(HostError::Busy) => {
                    let until = host.now(Clock::Monotonic).saturating_add(PAUSE);
                    self.wait(host, &[], until)?;
                }
                Err(HostError::BadName) => return Err(Errno::EINVAL),
                sent => return Ok(sent?),
            }
        }
    }

    /// A descriptor for a new open file. `hold`: the object is held for others only.
    fn open_new(&mut self, host: &mut impl Host, object: Object, flags: u32, hold: bool) -> Reply {
        self.files.check_room(1, self.open_files())?;
        if hold {
            object.hold(host);
        }
        let open = Open::new(host, object, flags & raw::O_ACCMODE);
        self.files
            .open(open, self.open_files(), flags & raw::O_CLOEXEC != 0)
    }

    /// Map memory of the card, with the `offset` that `MAP` said for it.
    pub(crate) fn map_card(
        &mut self,
        host: &mut impl Host,
        card: Card,
        place: Place,
        [len, offset]: [u64; 2],
        prot: Protection,
    ) -> Reply {
        let blob = u32::try_from(offset >> PLACE).map_err(|_| Errno::EINVAL)?;
        let offset = offset & ((1 << PLACE) - 1);
        let (node, _, size) = cards(host)?.blob(card, blob).map_err(|_| Errno::EINVAL)?;
        if offset.checked_add(len).is_none_or(|end| end > size) {
            return Err(Errno::EINVAL);
        }
        let file = SharedFile {
            node,
            offset,
            writable: true,
        };
        // Until the mapping holds it.
        host.files().hold(node);
        // A question, so that the group knows it before the host asks there for the pages.
        let held = host.files().metadata(node).map_err(Errno::from);
        let mapped = held.and_then(|_| self.memory.map_file(host, place, len, prot, file));
        host.files().release(node);
        mapped
    }
}

fn cards(host: &mut impl Host) -> Result<&mut dyn Cards, Errno> {
    host.cards().ok_or(Errno::ENODEV)
}
