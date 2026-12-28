// SPDX-License-Identifier: MIT OR Apache-2.0
//! Registers, descriptors and the decisions of the driver that need no hardware. The register
//! names are Cadence's ("GEM_GXL"), as AMD's Zynq UltraScale+ manual (UG1085, UG1087) prints them.

pub const PAGE: u64 = 4096;
/// The registers, and RP1's own for the port behind them.
pub const REGISTER_PAGES: u64 = 8;

pub const CONTROL: u64 = 0x000;
pub const RECEIVE_ON: u32 = 1 << 2;
pub const TRANSMIT_ON: u32 = 1 << 3;
pub const MANAGEMENT_ON: u32 = 1 << 4;
pub const CLEAR_COUNTERS: u32 = 1 << 5;
pub const TRANSMIT_START: u32 = 1 << 9;

pub const CONFIG: u64 = 0x004;
const FULL_DUPLEX: u32 = 1 << 1;
/// Frames up to 1536 bytes instead of 1518.
const LONG_FRAMES: u32 = 1 << 8;
const GIGABIT: u32 = 1 << 10;
/// Do not store the checksum at the end of a frame.
const DROP_CHECKSUM: u32 = 1 << 17;
/// The management clock is the bus clock divided by 96: 2.1 MHz at RP1's 200 MHz.
const MANAGEMENT_CLOCK: u32 = 5 << 18;

pub const STATUS: u64 = 0x008;
pub const MANAGEMENT_IDLE: u32 = 1 << 2;

pub const USER: u64 = 0x00c;
/// The port to the chip on the cable is RGMII.
pub const USER_RGMII: u32 = 1;

pub const DMA_CONFIG: u64 = 0x010;
/// Bursts of 16, all of the packet memory for both directions, 64-bit descriptors.
pub const DMA_CONFIG_VALUE: u32 =
    16 | 3 << 8 | 1 << 10 | ((BUFFER_BYTES / 64) as u32) << 16 | 1 << 30;

pub const TRANSMIT_STATUS: u64 = 0x014;
pub const TRANSMIT_GOING: u32 = 1 << 3;
/// Too many collisions, a failed read from memory, a frame that arrived too late from there.
pub const TRANSMIT_ERRORS: u32 = 1 << 2 | 1 << 4 | 1 << 6;
pub const RECEIVE_RING: u64 = 0x018;
pub const TRANSMIT_RING: u64 = 0x01c;
pub const RECEIVE_STATUS: u64 = 0x020;
/// The interrupt status, by writing the bits back or by reading, depending on how it was built.
pub const INTERRUPTS: u64 = 0x024;
pub const INTERRUPTS_ON: u64 = 0x028;
pub const INTERRUPTS_OFF: u64 = 0x02c;
/// Received, no free buffer, transmit errors (3), transmitted, overrun, failed memory access.
pub const WANTED: u32 = 1 << 1 | 1 << 2 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 | 1 << 10 | 1 << 11;
/// The memory did not take or give data: the device's addresses are wrong.
pub const MEMORY_FAILED: u32 = 1 << 11;
pub const MANAGEMENT: u64 = 0x034;
/// Begin to send or to store a frame before all of it is there: off.
pub const EARLY: [u64; 2] = [0x040, 0x044];
/// Up to 8 reads and 8 writes to memory under way at once, the writes until they are answered.
pub const PIPELINE: u64 = 0x054;
pub const PIPELINE_VALUE: u32 = 8 | 8 << 8 | 1 << 16;
/// The address of this port. The kernel or the firmware filled it in.
pub const ADDRESS: [u64; 2] = [0x088, 0x08c];
pub const REVISION: u64 = 0x0fc;
/// How it was built: the width of its memory bus, its queues, and 64-bit addresses.
pub const BUILT_1: u64 = 0x280;
pub const BUILT_6: u64 = 0x294;
pub const BUILT_64_BIT: u32 = 1 << 23;
/// Rings of the queues from 1 on, and the upper half of all rings' addresses.
pub const TRANSMIT_RINGS: u64 = 0x440;
pub const RECEIVE_RINGS: u64 = 0x480;
pub const TRANSMIT_RING_HIGH: u64 = 0x4c8;
pub const RECEIVE_RING_HIGH: u64 = 0x4d4;

/// The queues it has besides queue 0, as bits.
pub fn queues(built_6: u32) -> u32 {
    built_6 & 0xfe
}

/// The configuration register: gigabit, both directions at once.
pub fn config(built_1: u32) -> u32 {
    let width = match built_1 >> 25 & 7 {
        4 => 2,
        2 => 1,
        _ => 0,
    };
    FULL_DUPLEX | LONG_FRAMES | GIGABIT | DROP_CHECKSUM | MANAGEMENT_CLOCK | width << 21
}

/// The port's address from its two registers. `None`: nobody filled it in.
pub fn mac([low, high]: [u32; 2]) -> Option<[u8; 6]> {
    let l = low.to_le_bytes();
    let h = high.to_le_bytes();
    let mac = [l[0], l[1], l[2], l[3], h[0], h[1]];
    // Not all zeros, and one station's, not a group's.
    (mac != [0; 6] && mac[0] & 1 == 0).then_some(mac)
}

/// The shared memory: one page of descriptors, then the buffers.
pub const DMA_PAGES: u64 = 64;
/// Four words: the buffer's address, flags, the upper half of the address, nothing.
pub const DESCRIPTOR_BYTES: u64 = 16;
pub const RECEIVE_BUFFERS: u64 = 94;
pub const TRANSMIT_BUFFERS: u64 = 32;
pub const BUFFER_BYTES: u64 = 2048;
pub const RECEIVE_DESCRIPTORS: u64 = 0;
pub const TRANSMIT_DESCRIPTORS: u64 = RECEIVE_BUFFERS * DESCRIPTOR_BYTES;
/// One each for the queues that are not used.
pub const NO_TRANSMIT: u64 = TRANSMIT_DESCRIPTORS + TRANSMIT_BUFFERS * DESCRIPTOR_BYTES;
pub const NO_RECEIVE: u64 = NO_TRANSMIT + DESCRIPTOR_BYTES;
pub const RECEIVE_DATA: u64 = PAGE;
pub const TRANSMIT_DATA: u64 = RECEIVE_DATA + RECEIVE_BUFFERS * BUFFER_BYTES;
const _: () = assert!(NO_RECEIVE + DESCRIPTOR_BYTES <= PAGE);
const _: () = assert!(TRANSMIT_DATA + TRANSMIT_BUFFERS * BUFFER_BYTES <= DMA_PAGES * PAGE);
const _: () = assert!(DMA_PAGES.is_power_of_two());

/// First word of a receive descriptor: the driver has the buffer; the ring's last one.
pub const RECEIVED: u32 = 1;
pub const RECEIVE_LAST: u32 = 2;
/// Second word of a transmit descriptor: the driver has the buffer; the ring's last one; the
/// frame ends here.
pub const SENT: u32 = 1 << 31;
pub const TRANSMIT_LAST: u32 = 1 << 30;
const FRAME_END: u32 = 1 << 15;

/// The first word of receive descriptor `n`, with its buffer free for a frame.
pub fn receive_word(n: u64, buffer: u64) -> u32 {
    buffer as u32
        | if n + 1 == RECEIVE_BUFFERS {
            RECEIVE_LAST
        } else {
            0
        }
}

/// The length of a received frame. `None`: it is not whole in this one buffer.
pub fn received(flags: u32) -> Option<usize> {
    const START_AND_END: u32 = 3 << 14;
    (flags & START_AND_END == START_AND_END).then_some((flags & 0x1fff) as usize)
}

/// The second word of transmit descriptor `n`: `length` bytes to send, or nothing.
pub fn transmit_word(n: u64, length: Option<usize>) -> u32 {
    let last = if n + 1 == TRANSMIT_BUFFERS {
        TRANSMIT_LAST
    } else {
        0
    };
    match length {
        Some(length) => last | FRAME_END | length as u32 & 0x3fff,
        None => last | SENT,
    }
}

/// One read (`None`) or write of register `register` of the chip at `address`, for
/// [`MANAGEMENT`] (IEEE 802.3, clause 22).
pub fn management(address: u32, register: u32, write: Option<u16>) -> u32 {
    let (operation, value) = match write {
        Some(value) => (1, u32::from(value)),
        None => (2, 0),
    };
    1 << 30 | operation << 28 | (address & 31) << 23 | (register & 31) << 18 | 2 << 16 | value
}

/// Registers of the chip on the cable (IEEE 802.3, clause 22 and 40).
pub mod phy {
    pub const CONTROL: u32 = 0;
    pub const RESET: u16 = 1 << 15;
    pub const NEGOTIATE: u16 = 1 << 12 | 1 << 9;
    pub const STATUS: u32 = 1;
    pub const LINK: u16 = 1 << 2;
    pub const NEGOTIATED: u16 = 1 << 5;
    pub const IDENTITY: u32 = 2;
    /// What it offers the other end: 10 and 100 Mbit/s, and 1000.
    pub const OFFER: u32 = 4;
    pub const OFFER_NOTHING: u16 = 1;
    pub const OFFER_1000: u32 = 9;
    pub const FULL_1000: u16 = 1 << 9;
    pub const ANSWER_1000: u32 = 10;
    const ANSWER_FULL_1000: u16 = 1 << 11;

    /// Broadcom's chips, by the upper half of the identity.
    pub const BROADCOM: u16 = 0x600d;
    /// Broadcom's own registers, which hold several each: auxiliary control and shadow.
    pub const AUXILIARY: u32 = 0x18;
    pub const AUXILIARY_READ_7: u16 = 7 << 12 | 7;
    pub const SHADOW: u32 = 0x1c;
    pub const SHADOW_READ_3: u16 = 3 << 10;
    const WRITE: u16 = 1 << 15;

    /// Auxiliary register 7 with the received clock delayed against the data. The board has
    /// wires of equal length, so the chip has to do it (`rgmii-id`).
    pub fn receive_delay(value: u16) -> u16 {
        WRITE | value & 0x0ff8 | 1 << 8 | 7
    }

    /// Shadow register 3 with the same for the other direction.
    pub fn transmit_delay(value: u16) -> u16 {
        WRITE | SHADOW_READ_3 | value & 0x3ff | 1 << 9
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Link {
        Down,
        /// Gigabit.
        Up,
        /// The other end answered, but has no gigabit.
        Slower,
    }

    pub fn link(status: u16, answer_1000: u16) -> Link {
        if status & NEGOTIATED == 0 {
            Link::Down
        } else if answer_1000 & ANSWER_FULL_1000 == 0 {
            Link::Slower
        } else if status & LINK != 0 {
            Link::Up
        } else {
            Link::Down
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors() {
        assert_eq!(receive_word(0, 0x1000_1000), 0x1000_1000);
        assert_eq!(receive_word(RECEIVE_BUFFERS - 1, 0x1000), 0x1002);
        assert_eq!(received(0xc000 | 60), Some(60));
        assert_eq!(received(0xc000 | 0x2000 | 1514), Some(1514));
        // The first part of a frame, and the last.
        assert_eq!(received(0x4000 | 60), None);
        assert_eq!(received(0x8000 | 60), None);
        assert_eq!(transmit_word(0, Some(1514)), 0x8000 | 1514);
        assert_eq!(transmit_word(0, None), 1 << 31);
        assert_eq!(transmit_word(TRANSMIT_BUFFERS - 1, None), 3 << 30);
    }

    #[test]
    fn port_address() {
        assert_eq!(
            mac([0x5634_1202, 0xffff_9a78]),
            Some([0x02, 0x12, 0x34, 0x56, 0x78, 0x9a])
        );
        assert_eq!(mac([0, 0]), None);
        assert_eq!(mac([u32::MAX, u32::MAX]), None);
    }

    #[test]
    fn configuration() {
        // Gigabit, full duplex, a 128-bit bus.
        assert_eq!(config(4 << 25), 0x0056_0502);
        assert_eq!(config(1 << 25) >> 21, 0);
        assert_eq!(DMA_CONFIG_VALUE, 0x4020_0710);
        assert_eq!(queues(0x0180_0003), 2);
    }

    #[test]
    fn management_frames() {
        assert_eq!(management(1, 2, None), 0x608a_0000);
        assert_eq!(management(1, 0, Some(0x1200)), 0x5082_1200);
    }

    #[test]
    fn links() {
        use phy::*;
        assert_eq!(link(0x7949, 0), Link::Down);
        assert_eq!(link(0x796d, 0x3c00), Link::Up);
        assert_eq!(link(0x7969, 0x3c00), Link::Down);
        assert_eq!(link(0x7969, 0), Link::Slower);
        assert_eq!(receive_delay(0x7067), 0x8167);
        assert_eq!(transmit_delay(0x0c00), 0x8e00);
    }
}
