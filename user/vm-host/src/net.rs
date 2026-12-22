// SPDX-License-Identifier: MIT OR Apache-2.0
//! The virtual network card between the guest and Toren (`virtio` device 1). Whole Ethernet frames,
//! without any of the optional shortcuts (checksums, large frames).

use super::memory::Memory;
use super::virtio::Transport;

/// The largest frame: two addresses, the type and 1500 bytes.
pub const FRAME_MAX: usize = 1514;
/// Before each frame. All zero, except the number of buffers for a frame to the guest.
const HEADER: usize = 12;
const RECEIVE: usize = 0;
const TRANSMIT: usize = 1;

const FEATURE_MAC: u64 = 1 << 5;
const FEATURE_STATUS: u64 = 1 << 16;
const LINK_UP: u8 = 1;

pub struct Net {
    transport: Transport<2>,
    /// The address, then the state of the link.
    config: [u8; 8],
}

impl Net {
    pub fn new(address: [u8; 6]) -> Self {
        let mut config = [0; 8];
        config[..6].copy_from_slice(&address);
        config[6] = LINK_UP;
        Self {
            transport: Transport::new(1, FEATURE_MAC | FEATURE_STATUS),
            config,
        }
    }

    pub fn read(&self, offset: u64, width: usize) -> u32 {
        self.transport.read(offset, width, &self.config)
    }

    /// Answers `true` if the guest may have sent something: call [`Net::sent`] until it has no more.
    pub fn write(&mut self, offset: u64, width: usize, value: u32) -> bool {
        self.transport.write(offset, width, value) == Some(TRANSMIT)
    }

    /// The guest's driver works.
    pub fn running(&self) -> bool {
        self.transport.running()
    }

    /// See [`Transport::interrupt`].
    pub fn interrupt(&self) -> bool {
        self.transport.interrupt()
    }

    /// The next frame from the guest. One of a wrong size is dropped.
    pub fn sent(&mut self, memory: &mut impl Memory, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let mut buffer = [0; HEADER + FRAME_MAX];
        loop {
            let chain = self.transport.take(memory, TRANSMIT)?;
            let length = self
                .transport
                .copy_from(memory, TRANSMIT, &chain, &mut buffer)?;
            self.transport.give_back(memory, TRANSMIT, chain, 0);
            if (HEADER + 14..=buffer.len()).contains(&length) {
                out[..length - HEADER].copy_from_slice(&buffer[HEADER..length]);
                return Some(length - HEADER);
            }
        }
    }

    /// Gives the guest a frame. `false`: it has no free buffer, and the frame is lost as on a real card.
    pub fn deliver(&mut self, memory: &mut impl Memory, frame: &[u8]) -> bool {
        if frame.len() > FRAME_MAX {
            return false;
        }
        let Some(chain) = self.transport.take(memory, RECEIVE) else {
            return false;
        };
        let mut buffer = [0; HEADER + FRAME_MAX];
        buffer[10] = 1;
        let length = HEADER + frame.len();
        buffer[HEADER..length].copy_from_slice(frame);
        let fits = self
            .transport
            .copy_to(memory, RECEIVE, &chain, &buffer[..length])
            .is_some();
        // A buffer too small goes back empty.
        self.transport
            .give_back(memory, RECEIVE, chain, if fits { length as u32 } else { 0 });
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::tests::Ram;
    use crate::virtio::tests::{describe, offer, start};

    fn card() -> (Net, Ram) {
        let mut net = Net::new([2, 0, 0, 0, 0, 1]);
        start::<2>(
            |offset, value| assert!(!net.write(offset, 4, value)),
            (FEATURE_MAC | FEATURE_STATUS) as u32,
        );
        (net, Ram(vec![0; 0x2_0000]))
    }

    #[test]
    fn frames_go_both_ways() {
        let (mut net, mut ram) = card();
        assert!(net.running());
        assert_eq!(
            (net.read(0x100, 1), net.read(0x105, 1), net.read(0x106, 2)),
            (2, 1, 1)
        );
        let mut out = [0; FRAME_MAX];
        // Linux sends the header and the frame as two buffers.
        describe(&mut ram, 0x4000, 0, 0x1_0000, 12, 1, 1);
        describe(&mut ram, 0x4000, 1, 0x1_1000, 60, 0, 0);
        assert!(ram.write(0x1_1000, &[7; 60]));
        offer(&mut ram, 0x4000, 1, 0);
        assert!(net.write(0x50, 4, 1));
        assert_eq!(net.sent(&mut ram, &mut out), Some(60));
        assert_eq!(out[..60], [7; 60]);
        assert_eq!(net.sent(&mut ram, &mut out), None);

        assert!(!net.deliver(&mut ram, &[9; 60]));
        describe(&mut ram, 0, 0, 0x1_2000, 1526, 2, 0);
        offer(&mut ram, 0, 1, 0);
        assert!(net.deliver(&mut ram, &[9; 60]));
        assert_eq!(ram.0[0x1_200a..0x1_200d], [1, 0, 9]);
        assert_eq!(ram.0[0x3008], 72);
        assert!(net.interrupt());
    }

    #[test]
    fn frames_of_a_wrong_size_are_dropped() {
        let (mut net, mut ram) = card();
        for (count, length) in [(1, 0), (2, 25), (3, 1527), (4, u32::MAX)] {
            describe(&mut ram, 0x4000, 0, 0x1_0000, length.min(0x1000), 0, 0);
            offer(&mut ram, 0x4000, count, 0);
            assert_eq!(net.sent(&mut ram, &mut [0; FRAME_MAX]), None, "{length}");
        }
        describe(&mut ram, 0, 0, 0x1_2000, 40, 2, 0);
        offer(&mut ram, 0, 1, 0);
        assert!(!net.deliver(&mut ram, &[9; 60]));
        assert_eq!(ram.0[0x3008], 0);
        assert!(!net.interrupt() || net.transport.running());
    }
}
