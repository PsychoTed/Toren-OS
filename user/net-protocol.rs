// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network protocol (protocol 8, version 1) between programs with the `net` capability and
//! `net-service`. See docs/NETWORK.md.
//!
//! A request that has to wait for the network (`RESOLVE`, `PING`) is answered when the result is
//! there, at the latest after its own time limit, and other requests are served meanwhile.
//! IPv4 addresses are four bytes in network order. Everything else is little-endian.

pub const PROTOCOL: u16 = 8;
pub const VERSION: u16 = 1;

/// Empty. Reply: `STATUS_BYTES` bytes, see [`Status`].
pub const STATUS: u32 = 1;
/// A host name, `1..=NAME_MAX` ASCII bytes. Reply: one to four IPv4 addresses.
pub const RESOLVE: u32 = 2;
/// An IPv4 address, `u32` time limit in milliseconds (`1..=PING_MAX_MS`). Sends one ICMP echo
/// request. Reply: `u64` nanoseconds until the answer came.
pub const PING: u32 = 3;

pub const NAME_MAX: usize = 253;
pub const PING_MAX_MS: u32 = 10_000;

/// Reply to a successful request.
pub const OK: u32 = 0;
/// Reply only: `u32` error code (`ERR_*`).
pub const FAILURE: u32 = 0xffff_ffff;
pub const ERR_MALFORMED: u32 = 1;
/// No network device, no cable, or no address yet ([`Status::state`] says which).
pub const ERR_OFFLINE: u32 = 2;
/// Too many requests are waiting already.
pub const ERR_BUSY: u32 = 3;
pub const ERR_TIMEOUT: u32 = 4;
/// The name does not exist, has no IPv4 address, or no name server answered.
pub const ERR_NOT_FOUND: u32 = 5;
/// Not an address that one machine can have (broadcast, multicast, 0.0.0.0).
pub const ERR_ADDRESS: u32 = 6;

/// [`Status::state`]: no driver has offered a network link.
pub const NO_DEVICE: u32 = 0;
/// The device reports no cable or no connection.
pub const NO_CARRIER: u32 = 1;
/// Waiting for an address (DHCP).
pub const CONFIGURING: u32 = 2;
pub const ONLINE: u32 = 3;

pub const STATUS_BYTES: usize = 32;
pub const DNS_SERVERS: usize = 3;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    pub state: u32,
    pub mac: [u8; 6],
    /// The rest is zero unless `state` is [`ONLINE`]. 0.0.0.0 stands for "none".
    pub prefix: u8,
    pub address: [u8; 4],
    pub router: [u8; 4],
    pub dns: [[u8; 4]; DNS_SERVERS],
}

impl Status {
    pub fn encode(&self) -> [u8; STATUS_BYTES] {
        let mut out = [0; STATUS_BYTES];
        out[..4].copy_from_slice(&self.state.to_le_bytes());
        out[4..10].copy_from_slice(&self.mac);
        out[10] = self.prefix;
        out[12..16].copy_from_slice(&self.address);
        out[16..20].copy_from_slice(&self.router);
        for (to, from) in out[20..32].as_chunks_mut::<4>().0.iter_mut().zip(&self.dns) {
            *to = *from;
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let b: &[u8; STATUS_BYTES] = bytes.try_into().ok()?;
        let four = |at: usize| [b[at], b[at + 1], b[at + 2], b[at + 3]];
        Some(Self {
            state: u32::from_le_bytes(four(0)),
            mac: [b[4], b[5], b[6], b[7], b[8], b[9]],
            prefix: b[10],
            address: four(12),
            router: four(16),
            dns: [four(20), four(24), four(28)],
        })
    }
}
