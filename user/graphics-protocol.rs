// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calls from a program's Linux library to `vm-host`, which has the graphics guest (docs/DRIVER_VM.md, "How a program's
//! drawing reaches the guest"): protocol 18, through the capability `graphics`.
//!
//! [`OPEN`] gives a connection of its own for each opening of `/dev/dri/renderD128`, and all other calls go through
//! the capability that it answers with. Several threads and copies of a program may use one connection at a time.
//!
//! Every reply has the op [`OK`], or [`FAILURE`] with a `u32` code. All numbers are little-endian.

pub const PROTOCOL: u16 = 18;
pub const VERSION: u16 = 1;

/// Empty, with a notification (SEND) that the program waits on. Reply: what the renderer can do ([`CAPSET_MAX`] bytes at
/// most, Venus's `capset`), with the connection (SEND | GRANT) and its [`State`] (READ | MAP, one page). The connection ends when
/// nobody can receive from the notification any more, or with [`CLOSE`]. [`ERR_NO_MEMORY`]: the program has [`CONNECTIONS`] already.
pub const OPEN: u32 = 1;
/// [`Area`], then the bytes of each piece (`u32`, whole pages), with as many memory objects (READ | WRITE | MAP), at most
/// [`PIECES`] in one call. The pieces lie one after another. An area with more takes several calls with the same head, and is there
/// after the last one, when the pieces add up to its size. Reply: `u32` 1 if it is there, 0 if more pieces are expected.
///
/// [`ERR_NUMBER`]: an area with this number is there already, and stays. After any other failure nothing is left of the new area, also
/// not of its earlier pieces, and the number is free. [`ERR_NO_MEMORY`]: the program has [`OBJECTS`] in its areas or the
/// connection [`AREAS`], or the guest's addresses or tables are full. Waiting does not help, dropping areas does.
///
/// The memory stays the program's. It may map it, pass it on and show it through another connection too.
pub const AREA: u32 = 2;
/// `u32`, an area's number, also of one that has not got all its pieces. Reply: empty. The guest lets go of the memory a little later, when
/// nothing of the program's there uses it any more, not even the card. Until then it counts as one of the program's areas, and its number
/// is taken ([`ERR_NUMBER`]): numbers that only rise never meet that.
pub const DROP: u32 = 3;
/// `u32`, a timeline below [`TIMELINES`], then the commands ([`COMMANDS_MAX`] bytes at most, whole `u32`s, may be none). Reply: `u64`,
/// their fence, when they are on their way to the guest and before they have been carried out. They have been, and all before
/// them in the timeline too, when [`State::done`] says that number or a higher one, which can be before the reply is read. Fences of a
/// timeline rise in the order in which `vm-host` took the calls, and begin with 1. [`ERR_BUSY`]: so much is on its way already
/// that the program has to wait for its notification and try again.
pub const SUBMIT: u32 = 4;
/// Empty. Reply: empty. Ends the connection and drops all its areas.
pub const CLOSE: u32 = 5;
/// Empty. Reply: empty, with a capability (SEND | GRANT) of its own for a program that the caller starts, so that its connections
/// and objects count apart from others'. Only for who got `graphics` from the kernel, others get [`ERR_MALFORMED`].
pub const PROGRAM: u32 = 6;

pub const OK: u32 = 0;
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
/// Too much on its way. Only from [`SUBMIT`].
pub const ERR_BUSY: u32 = 2;
/// Memory or a limit. Waiting does not help.
pub const ERR_NO_MEMORY: u32 = 3;
/// No graphics guest runs, or it has ended and with it everything in this connection. See [`State::LOST`].
pub const ERR_LOST: u32 = 4;
/// The number is taken, or no area has it.
pub const ERR_NUMBER: u32 = 5;

/// Of one program: one for each of its processes. Every Vulkan instance opens the card once.
pub const CONNECTIONS: usize = 64;
/// Of one connection. Vulkan promises as many allocations (`maxMemoryAllocationCount`).
pub const AREAS: usize = 4096;
/// Memory objects in all areas of one program. A guest has 16384 (`vm_map`), so that one program cannot take them all.
pub const OBJECTS: usize = 4096;
pub const PIECES: usize = 4;
pub const CAPSET_MAX: usize = 256;
/// Venus sends at most 256 bytes this way (Mesa 26.2.8), and the rest through a ring in shared memory.
pub const COMMANDS_MAX: usize = 3072;
/// Queues with an order of their own. 0 is the processor's, the others are Vulkan's queues.
pub const TIMELINES: usize = 64;
/// The bit raised in the program's notification when its [`State`] has changed.
pub const SIGNAL: u64 = 1;

const PAGE: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    /// The program chooses it: what Linux calls the resource's number. Not 0.
    pub number: u32,
    /// Bytes, whole pages.
    pub size: u64,
    /// Who uses it in the guest. `virglrenderer` cannot do both with one resource.
    pub reader: Reader,
}

/// Mesa says which it is with the resource's `blob_mem`, if the card answers 0 to `VIRTGPU_PARAM_HOST_VISIBLE` and 1 to
/// `VIRTGPU_PARAM_GUEST_VRAM`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The renderer itself: rings, commands and replies (`VIRTGPU_BLOB_MEM_HOST3D`).
    Renderer = 0,
    /// The card, through `VkImportMemoryResourceInfoMESA` (`VIRTGPU_BLOB_MEM_GUEST_VRAM`).
    Card = 1,
}

impl Area {
    pub const SIZE: usize = 16;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let mut out = [0; Self::SIZE];
        out[..4].copy_from_slice(&self.number.to_le_bytes());
        out[4] = self.reader as u8;
        out[8..].copy_from_slice(&self.size.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8; Self::SIZE]) -> Option<Self> {
        let [n0, n1, n2, n3, reader @ 0..=1, 0, 0, 0, size @ ..] = *bytes else {
            return None;
        };
        let area = Self {
            number: u32::from_le_bytes([n0, n1, n2, n3]),
            size: u64::from_le_bytes(size),
            reader: if reader == 1 {
                Reader::Card
            } else {
                Reader::Renderer
            },
        };
        (area.number != 0 && area.size != 0 && area.size.is_multiple_of(PAGE)).then_some(area)
    }
}

/// The page that only `vm-host` writes, as `AtomicU64`s: write with `Release`, read with `Acquire`. `vm-host` raises [`SIGNAL`]
/// after a change. Read it again after clearing the signal and before sleeping.
pub struct State;

impl State {
    /// Not 0 when the connection has ended without the program's doing: the card is lost to it. [`SIGNAL`] is raised for this
    /// too, no fence is passed any more, and every call but [`CLOSE`] answers [`ERR_LOST`]. The program's memory stays as it is.
    pub const LOST: usize = 0;

    /// Which `u64` holds the last fence that a timeline has passed.
    pub const fn done(timeline: usize) -> usize {
        assert!(timeline < TIMELINES);
        8 + timeline
    }
}
const _: () = assert!((State::done(TIMELINES - 1) + 1) * 8 <= PAGE as usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_survives_the_call_and_a_bad_one_does_not() {
        let area = Area {
            number: 7,
            size: 0x1_2345_6000,
            reader: Reader::Card,
        };
        assert_eq!(Area::decode(&area.encode()), Some(area));
        for bad in [
            Area { number: 0, ..area },
            Area { size: 0, ..area },
            Area { size: 4097, ..area },
        ] {
            assert_eq!(Area::decode(&bad.encode()), None);
        }
        let mut bytes = area.encode();
        bytes[4] = 2;
        assert_eq!(Area::decode(&bytes), None);
    }
}
