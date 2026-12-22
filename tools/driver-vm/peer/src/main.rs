// SPDX-License-Identifier: MIT OR Apache-2.0
//! Toren's side of the driver VM, on the host: the protocols of `user/net-service` over QEMU's
//! `dgram` network. `driver-vm-peer OWN-PORT QEMU-PORT MAC` gets an address and pings the router
//! 20 times through the guest.

extern crate alloc;

#[path = "../../../../user/net-link.rs"]
#[allow(dead_code)] // only the frame size
mod net_link;
#[path = "../../../../user/net-protocol.rs"]
#[allow(dead_code)] // the clients' side
mod protocol;
#[path = "../../../../user/net-service/src/stack.rs"]
#[allow(dead_code)] // name lookup, and timers (this program polls)
mod stack;

use stack::{Outcome, RANDOM, Stack};
use std::net::UdpSocket;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const PINGS: usize = 20;
const LIMIT: Duration = Duration::from_secs(20);

struct Wire(UdpSocket);

impl stack::Link for Wire {
    fn receive(&mut self, out: &mut [u8; net_link::FRAME_MAX]) -> Option<usize> {
        self.0.recv(out).ok()
    }
    fn can_send(&mut self) -> bool {
        true
    }
    fn send(&mut self, frame: &[u8]) {
        // Lost frames are part of a network.
        let _ = self.0.send(frame);
    }
}

fn arguments() -> Option<(u16, u16, [u8; 6])> {
    let mut args = std::env::args().skip(1);
    let own = args.next()?.parse().ok()?;
    let qemu = args.next()?.parse().ok()?;
    let bytes: Option<Vec<u8>> = args
        .next()?
        .split(':')
        .map(|part| u8::from_str_radix(part, 16).ok())
        .collect();
    Some((own, qemu, bytes?.try_into().ok()?))
}

fn main() -> ExitCode {
    let Some((own, qemu, mac)) = arguments() else {
        eprintln!("usage: driver-vm-peer OWN-PORT QEMU-PORT MAC");
        return ExitCode::from(2);
    };
    let socket = UdpSocket::bind(("127.0.0.1", own)).expect("own port");
    socket.connect(("127.0.0.1", qemu)).expect("QEMU's port");
    socket.set_nonblocking(true).expect("non-blocking socket");
    let mut wire = Wire(socket);
    // Fixed "random" bytes: this is a test against QEMU's own small network.
    let mut stack = Stack::new(mac, 1500, [0x37; RANDOM], 0);
    stack.set_carrier(true);

    let start = Instant::now();
    let mut times = Vec::new();
    let mut waiting = false;
    while start.elapsed() < LIMIT {
        let now = start.elapsed().as_nanos() as u64;
        stack.poll(&mut wire, now);
        while let Some((_, result)) = stack.finished(now) {
            waiting = false;
            match result {
                Ok(Outcome::Echo(ns)) => times.push(ns),
                other => {
                    println!("FAIL ping: {other:?}");
                    return ExitCode::FAILURE;
                }
            }
        }
        if times.len() == PINGS {
            times.sort_unstable();
            println!("OK {PINGS} pings, median {} us", times[PINGS / 2] / 1000);
            return ExitCode::SUCCESS;
        }
        let status = stack.status();
        if status.state == protocol::ONLINE && !waiting {
            if times.is_empty() {
                println!("OK address {:?} from {:?}", status.address, status.router);
            }
            waiting = stack.ping(status.router, 2000, now).is_ok();
        }
        std::thread::sleep(Duration::from_micros(50));
    }
    println!("FAIL no answer, {:?}", stack.status());
    ExitCode::FAILURE
}
