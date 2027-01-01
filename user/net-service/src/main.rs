// SPDX-License-Identifier: MIT OR Apache-2.0
//! The network service (ADR-0032, docs/NETWORK.md): addresses, names and connections for every
//! program with the network capability, over whatever network link a driver offers.
//!
//! It parses everything that comes from the network, so it is the process without a device:
//! no DMA, no files, no display.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
extern crate alloc;

#[cfg(target_os = "none")]
mod doors;
#[cfg(target_os = "none")]
mod heap;
#[cfg(any(test, target_os = "none"))]
mod loopback;
#[cfg(test)]
mod loopback_tests;
#[cfg(any(test, target_os = "none"))]
mod names;
#[cfg(test)]
mod names_tests;
#[cfg(any(test, target_os = "none"))]
mod neighbours;
#[cfg(any(test, target_os = "none"))]
#[path = "../../net-link.rs"]
#[allow(dead_code)] // shared with the drivers
mod net_link;
#[cfg(any(test, target_os = "none"))]
mod ntp;
#[cfg(target_os = "none")]
mod pages;
#[cfg(any(test, target_os = "none"))]
mod places;
#[cfg(any(test, target_os = "none"))]
#[path = "../../net-protocol.rs"]
#[allow(dead_code)] // shared with the clients
mod protocol;
#[cfg(test)]
mod protocol_tests;
#[cfg(any(test, target_os = "none"))]
mod rights;
#[cfg(target_os = "none")]
mod server;
#[cfg(any(test, target_os = "none"))]
mod stack;
#[cfg(any(test, target_os = "none"))]
mod tcp;
#[cfg(test)]
mod tcp_tests;
#[cfg(test)]
mod tests;
#[cfg(any(test, target_os = "none"))]
mod udp;
#[cfg(test)]
mod udp_tests;

#[cfg(target_os = "none")]
libtoren::entry!(server::run);
