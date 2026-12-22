// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stack against a small network of its own (a router that is also the DHCP and name
//! server), and the shared memory ring against itself and a hostile peer.

use crate::net_link::{BYTES, Broken, FRAME_MAX, Ring, SLOTS};
use crate::protocol::*;
use crate::stack::{Link, Outcome, RANDOM, Stack};
use proptest::prelude::*;
use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::*;
use std::collections::VecDeque;
use std::result::Result;

const MS: u64 = 1_000_000;
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ROUTER_MAC: EthernetAddress = EthernetAddress([2, 0, 0, 0, 0, 2]);
const ROUTER: Ipv4Address = Ipv4Address::new(10, 0, 2, 2);
const GIVEN: Ipv4Address = Ipv4Address::new(10, 0, 2, 15);
const OUTSIDE: Ipv4Address = Ipv4Address::new(192, 0, 2, 7);

/// The network at the other end of the cable.
struct Net {
    to_stack: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
    /// Off: DHCP requests go unanswered.
    dhcp: bool,
    /// What DHCP hands out.
    given: Ipv4Address,
    /// Changes the ping data on the way back.
    corrupt_ping: bool,
    room: usize,
}

impl Net {
    fn new() -> Self {
        Self {
            to_stack: VecDeque::new(),
            sent: vec![],
            dhcp: true,
            given: GIVEN,
            corrupt_ping: false,
            room: usize::MAX,
        }
    }

    fn ethernet(&mut self, kind: EthernetProtocol, to: EthernetAddress, payload: &[u8]) {
        let mut bytes = vec![0; 14 + payload.len()];
        let mut frame = EthernetFrame::new_unchecked(&mut bytes);
        frame.set_src_addr(ROUTER_MAC);
        frame.set_dst_addr(to);
        frame.set_ethertype(kind);
        frame.payload_mut().copy_from_slice(payload);
        self.to_stack.push_back(bytes);
    }

    fn ip(&mut self, from: Ipv4Address, to: Ipv4Address, protocol: IpProtocol, payload: &[u8]) {
        let repr = Ipv4Repr {
            src_addr: from,
            dst_addr: to,
            next_header: protocol,
            payload_len: payload.len(),
            hop_limit: 64,
        };
        let mut bytes = vec![0; repr.buffer_len() + payload.len()];
        let mut packet = Ipv4Packet::new_unchecked(&mut bytes);
        repr.emit(&mut packet, &ChecksumCapabilities::default());
        packet.payload_mut().copy_from_slice(payload);
        self.ethernet(EthernetProtocol::Ipv4, EthernetAddress(MAC), &bytes);
    }

    fn udp(&mut self, to: Ipv4Address, ports: (u16, u16), payload: &[u8]) {
        let repr = UdpRepr {
            src_port: ports.0,
            dst_port: ports.1,
        };
        let mut bytes = vec![0; 8 + payload.len()];
        repr.emit(
            &mut UdpPacket::new_unchecked(&mut bytes),
            &ROUTER.into(),
            &to.into(),
            payload.len(),
            |out| out.copy_from_slice(payload),
            &ChecksumCapabilities::default(),
        );
        self.ip(ROUTER, to, IpProtocol::Udp, &bytes);
    }

    fn answer(&mut self, bytes: &[u8]) {
        let frame = EthernetFrame::new_checked(bytes).unwrap();
        assert_eq!(frame.src_addr(), EthernetAddress(MAC));
        match frame.ethertype() {
            EthernetProtocol::Arp => {
                let arp = ArpRepr::parse(&ArpPacket::new_checked(frame.payload()).unwrap());
                if let Ok(ArpRepr::EthernetIpv4 {
                    operation: ArpOperation::Request,
                    source_protocol_addr,
                    target_protocol_addr: ROUTER,
                    ..
                }) = arp
                {
                    let reply = ArpRepr::EthernetIpv4 {
                        operation: ArpOperation::Reply,
                        source_hardware_addr: ROUTER_MAC,
                        source_protocol_addr: ROUTER,
                        target_hardware_addr: EthernetAddress(MAC),
                        target_protocol_addr: source_protocol_addr,
                    };
                    let mut out = vec![0; reply.buffer_len()];
                    reply.emit(&mut ArpPacket::new_unchecked(&mut out));
                    self.ethernet(EthernetProtocol::Arp, EthernetAddress(MAC), &out);
                }
            }
            EthernetProtocol::Ipv4 => {
                let packet = Ipv4Packet::new_checked(frame.payload()).unwrap();
                match packet.next_header() {
                    IpProtocol::Udp => {
                        let udp = UdpPacket::new_checked(packet.payload()).unwrap();
                        match udp.dst_port() {
                            67 => self.answer_dhcp(udp.payload()),
                            53 => self.answer_dns(udp.src_port(), udp.payload()),
                            port => panic!("unexpected port {port}"),
                        }
                    }
                    IpProtocol::Icmp => {
                        let mut reply = packet.payload().to_vec();
                        reply[0] = 0; // echo reply
                        if self.corrupt_ping {
                            *reply.last_mut().unwrap() ^= 1;
                        }
                        Icmpv4Packet::new_unchecked(&mut reply).fill_checksum();
                        self.ip(
                            packet.dst_addr(),
                            packet.src_addr(),
                            IpProtocol::Icmp,
                            &reply,
                        );
                    }
                    other => panic!("unexpected protocol {other}"),
                }
            }
            other => panic!("unexpected frame {other}"),
        }
    }

    fn answer_dhcp(&mut self, bytes: &[u8]) {
        if !self.dhcp {
            return;
        }
        let packet = DhcpPacket::new_checked(bytes).unwrap();
        let request = DhcpRepr::parse(&packet).unwrap();
        let reply = DhcpRepr {
            message_type: match request.message_type {
                DhcpMessageType::Discover => DhcpMessageType::Offer,
                _ => DhcpMessageType::Ack,
            },
            transaction_id: request.transaction_id,
            secs: 0,
            client_hardware_address: EthernetAddress(MAC),
            client_ip: Ipv4Address::UNSPECIFIED,
            your_ip: self.given,
            server_ip: ROUTER,
            router: Some(ROUTER),
            subnet_mask: Some(Ipv4Address::new(255, 255, 255, 0)),
            relay_agent_ip: Ipv4Address::UNSPECIFIED,
            broadcast: false,
            requested_ip: None,
            client_identifier: None,
            server_identifier: Some(ROUTER),
            parameter_request_list: None,
            dns_servers: Some([ROUTER].into_iter().collect()),
            max_size: None,
            lease_duration: Some(3600),
            renew_duration: None,
            rebind_duration: None,
            additional_options: &[],
        };
        let mut out = vec![0; reply.buffer_len()];
        reply
            .emit(&mut DhcpPacket::new_unchecked(&mut out))
            .unwrap();
        self.udp(self.given, (67, 68), &out);
    }

    /// `toren.test` has two addresses, every other name none.
    fn answer_dns(&mut self, port: u16, query: &[u8]) {
        let known = query.windows(12).any(|w| w == b"\x05toren\x04test\x00");
        let mut out = query.to_vec();
        // A response, recursion available; name error for an unknown name.
        out[2] = 0x81;
        out[3] = if known { 0x80 } else { 0x83 };
        if known {
            out[7] = 2;
            for last in [7, 8] {
                out.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, last]);
            }
        }
        self.udp(GIVEN, (53, port), &out);
    }
}

impl Link for Net {
    fn receive(&mut self, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let frame = self.to_stack.pop_front()?;
        out[..frame.len()].copy_from_slice(&frame);
        Some(frame.len())
    }
    fn can_send(&mut self) -> bool {
        self.room > 0
    }
    fn send(&mut self, frame: &[u8]) {
        self.room -= 1;
        self.sent.push(frame.to_vec());
        self.answer(frame);
    }
}

fn stack() -> Stack {
    let mut stack = Stack::new(MAC, 1500, [0x5a; RANDOM], 0);
    stack.set_carrier(true);
    stack
}

/// Runs the stack on its own timers until `until`, or until a request is done.
fn run(
    stack: &mut Stack,
    net: &mut Net,
    now: &mut u64,
    until: u64,
) -> Option<(usize, Result<Outcome, u32>)> {
    loop {
        // A new frame wakes the service, as here.
        while stack.poll(net, *now) || (!net.to_stack.is_empty() && net.room > 0) {}
        if let Some(done) = stack.finished(*now) {
            return Some(done);
        }
        let next = stack.next_poll(*now).unwrap_or(until).max(*now + MS);
        if next > until {
            *now = until;
            return None;
        }
        *now = next;
    }
}

fn online() -> (Stack, Net, u64) {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    run(&mut stack, &mut net, &mut now, 2_000 * MS);
    assert_eq!(stack.status().state, ONLINE);
    (stack, net, now)
}

#[test]
fn dhcp_gives_an_address() {
    let (stack, _, _) = online();
    let status = stack.status();
    assert_eq!(
        status,
        Status {
            state: ONLINE,
            mac: MAC,
            prefix: 24,
            address: GIVEN.octets(),
            router: ROUTER.octets(),
            dns: [ROUTER.octets(), [0; 4], [0; 4]],
        }
    );
    assert_eq!(Status::decode(&status.encode()), Some(status));
}

#[test]
fn without_a_connection_or_an_address_requests_fail_at_once() {
    let mut stack = Stack::new(MAC, 1500, [1; RANDOM], 0);
    let mut net = Net::new();
    net.dhcp = false;
    assert!(!stack.poll(&mut net, 0));
    assert!(net.sent.is_empty());
    assert_eq!(stack.status().state, NO_CARRIER);
    stack.set_carrier(true);
    let mut now = 0;
    run(&mut stack, &mut net, &mut now, 30_000 * MS);
    assert!(net.sent.len() > 1, "DHCP asks again");
    assert_eq!(stack.status().state, CONFIGURING);
    assert_eq!(stack.ping(ROUTER.octets(), 1000, now), Err(ERR_OFFLINE));
    assert_eq!(stack.resolve(b"toren.test", now), Err(ERR_OFFLINE));
    // The server comes back.
    net.dhcp = true;
    run(&mut stack, &mut net, &mut now, 200_000 * MS);
    assert_eq!(stack.status().state, ONLINE);
}

#[test]
fn an_address_no_machine_can_have_is_refused() {
    for given in [
        Ipv4Address::BROADCAST,
        Ipv4Address::new(224, 0, 0, 1),
        Ipv4Address::new(0, 1, 2, 3),
    ] {
        let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
        net.given = given;
        run(&mut stack, &mut net, &mut now, 20_000 * MS);
        assert_eq!(stack.status().state, CONFIGURING, "{given}");
    }
}

#[test]
fn names_become_addresses() {
    let (mut stack, mut net, mut now) = online();
    let slot = stack.resolve(b"toren.test", now).unwrap();
    let until = now + 20_000 * MS;
    let mut addresses = [[0; 4]; 4];
    addresses[0] = [192, 0, 2, 7];
    addresses[1] = [192, 0, 2, 8];
    assert_eq!(
        run(&mut stack, &mut net, &mut now, until),
        Some((slot, Ok(Outcome::Addresses(addresses, 2))))
    );
    let slot = stack.resolve(b"nowhere.test", now).unwrap();
    assert_eq!(
        run(&mut stack, &mut net, &mut now, until),
        Some((slot, Err(ERR_NOT_FOUND)))
    );
    let long = [b'a'; NAME_MAX + 1];
    for bad in [&b""[..], b"a b", b"a..b", b"\xc3\xa5.se", b"a\0", &long] {
        assert_eq!(stack.resolve(bad, now), Err(ERR_MALFORMED), "{bad:?}");
    }
}

#[test]
fn ping_through_the_router() {
    let (mut stack, mut net, mut now) = online();
    for address in [ROUTER, OUTSIDE] {
        let slot = stack.ping(address.octets(), 1000, now).unwrap();
        let until = now + 5_000 * MS;
        let done = run(&mut stack, &mut net, &mut now, until);
        assert!(
            matches!(done, Some((s, Ok(Outcome::Echo(_)))) if s == slot),
            "{done:?}"
        );
    }
    for bad in [[0; 4], [255; 4], [224, 0, 0, 1]] {
        assert_eq!(stack.ping(bad, 1000, now), Err(ERR_ADDRESS));
    }
    assert_eq!(stack.ping([1; 4], 0, now), Err(ERR_MALFORMED));
    assert_eq!(stack.ping([1; 4], PING_MAX_MS + 1, now), Err(ERR_MALFORMED));
}

#[test]
fn an_answer_with_other_data_does_not_count() {
    let (mut stack, mut net, mut now) = online();
    net.corrupt_ping = true;
    stack.ping(ROUTER.octets(), 1000, now).unwrap();
    let until = now + 5_000 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert_eq!(done, Some((0, Err(ERR_TIMEOUT))));
}

#[test]
fn a_silent_neighbour_does_not_hold_up_the_others() {
    let (mut stack, mut net, mut now) = online();
    let silent = stack.ping([10, 0, 2, 99], 3000, now).unwrap();
    let start = now;
    let until = now + 10_000 * MS;
    let other = stack.ping(ROUTER.octets(), 3000, now).unwrap();
    let first = run(&mut stack, &mut net, &mut now, until);
    assert!(matches!(first, Some((s, Ok(_))) if s == other), "{first:?}");
    let second = run(&mut stack, &mut net, &mut now, until);
    assert_eq!(second, Some((silent, Err(ERR_TIMEOUT))));
    assert!((3000 * MS..3100 * MS).contains(&(now - start)));
}

#[test]
fn requests_are_limited_and_end_with_the_connection() {
    let (mut stack, mut net, mut now) = online();
    for _ in 0..8 {
        stack.ping([10, 0, 2, 99], 3000, now).unwrap();
    }
    assert_eq!(stack.ping(ROUTER.octets(), 3000, now), Err(ERR_BUSY));
    assert_eq!(stack.resolve(b"toren.test", now), Err(ERR_BUSY));
    stack.set_carrier(false);
    for _ in 0..8 {
        assert_eq!(stack.finished(now).unwrap().1, Err(ERR_OFFLINE));
    }
    assert_eq!(stack.finished(now), None);
    assert_eq!(stack.status().state, NO_CARRIER);
    // Another network: asks for an address again.
    stack.set_carrier(true);
    net.given = Ipv4Address::new(10, 0, 2, 77);
    let until = now + 20_000 * MS;
    run(&mut stack, &mut net, &mut now, until);
    assert_eq!(stack.status().address, [10, 0, 2, 77]);
}

#[test]
fn a_full_link_delays_but_loses_nothing() {
    let (mut stack, mut net, mut now) = online();
    net.room = 0;
    let slot = stack.ping(ROUTER.octets(), 3000, now).unwrap();
    let until = now + 1_000 * MS;
    assert_eq!(run(&mut stack, &mut net, &mut now, until), None);
    net.room = usize::MAX;
    let until = now + 5_000 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert!(matches!(done, Some((s, Ok(_))) if s == slot), "{done:?}");
}

proptest! {
    /// Frames nobody would send, and the network's own answers with bytes changed or cut.
    #[test]
    fn no_frame_can_stop_the_stack(
        noise in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 14..200), 0..8),
        changes in proptest::collection::vec((any::<usize>(), any::<u8>(), any::<usize>()), 1..40),
        kind in 0..3u8,
    ) {
        let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
        let mut changes = changes.into_iter();
        for mut frame in noise {
            // To this machine, and of a type it reads.
            frame[..6].copy_from_slice(&MAC);
            frame[12..14].copy_from_slice(&[[8, 0], [8, 6], [0x86, 0xdd]][usize::from(kind)]);
            net.to_stack.push_back(frame);
        }
        for _ in 0..60 {
            stack.poll(&mut net, now);
            while stack.finished(now).is_some() {}
            let _ = stack.resolve(b"toren.test", now);
            let _ = stack.ping(ROUTER.octets(), 500, now);
            for frame in &mut net.to_stack {
                if let Some((at, value, cut)) = changes.next() {
                    let at = at % frame.len();
                    frame[at] ^= value;
                    frame.truncate((cut % (frame.len() * 4)).max(14));
                }
            }
            now += 100 * MS;
        }
        // With the changes used up, everything works again.
        let until = now + 300_000 * MS;
        while now < until && stack.status().state != ONLINE {
            run(&mut stack, &mut net, &mut now, until);
        }
        prop_assert_eq!(stack.status().state, ONLINE);
    }
}

/// Page-aligned zeroed memory, as a memory object is.
fn object() -> *mut u8 {
    let layout = std::alloc::Layout::from_size_align(BYTES, 4096).unwrap();
    // SAFETY: the size is not zero. The tests leak it.
    unsafe { std::alloc::alloc_zeroed(layout) }
}

fn pair() -> (Ring, Ring) {
    let (a, b) = (object(), object());
    // SAFETY: fresh zeroed objects of `BYTES`, never freed; one ring per side.
    unsafe { (Ring::new(a, b), Ring::new(b, a)) }
}

#[test]
fn the_ring_keeps_order_and_wakes_a_waiting_sender() {
    let (mut a, mut b) = pair();
    let mut buffer = [0; FRAME_MAX];
    for round in 0..500u32 {
        for n in 0..SLOTS {
            let frame = [(round + n) as u8; 60];
            assert_eq!(a.send(&frame), Ok(true));
        }
        assert_eq!(a.send(&[0; 60]), Ok(false));
        assert!(a.take_signal());
        assert!(!a.take_signal());
        for n in 0..SLOTS {
            assert_eq!(b.receive(&mut buffer), Ok(Some(60)));
            assert_eq!(buffer[..60], [(round + n) as u8; 60]);
        }
        assert_eq!(b.receive(&mut buffer), Ok(None));
        // `a` waits for room, so it must hear of it.
        assert!(b.take_signal());
        assert_eq!(a.can_send(), Ok(true));
    }
    assert_eq!(a.send(&[0; 13]), Ok(false));
    assert_eq!(a.send(&[0; FRAME_MAX + 1]), Ok(false));
    assert!(!b.carrier());
    a.set_carrier(true);
    assert!(b.carrier() && a.take_signal());
}

#[test]
fn the_ring_works_between_threads() {
    struct Side(Ring);
    // SAFETY: each ring moves to one thread; the shared memory is accessed by the protocol.
    unsafe impl Send for Side {}
    const FRAMES: u32 = 200_000;
    let (a, b) = pair();
    let (mut a, mut b) = (Side(a), Side(b));
    let sender = std::thread::spawn(move || {
        let a = &mut a;
        for n in 0..FRAMES {
            let mut frame = [0; 64];
            frame[..4].copy_from_slice(&n.to_le_bytes());
            frame[60..].copy_from_slice(&n.to_le_bytes());
            while !a.0.send(&frame).unwrap() {
                std::thread::yield_now();
            }
        }
    });
    let side = &mut b;
    let mut buffer = [0; FRAME_MAX];
    for n in 0..FRAMES {
        while side.0.receive(&mut buffer).unwrap().is_none() {
            std::thread::yield_now();
        }
        assert_eq!(buffer[..4], n.to_le_bytes());
        assert_eq!(buffer[60..64], n.to_le_bytes());
    }
    sender.join().unwrap();
}

proptest! {
    /// Whatever the other side writes into its object, the ring answers with a frame, nothing or
    /// `Broken`, and never touches memory outside the two objects (the counters it trusts are
    /// its own).
    #[test]
    fn a_hostile_peer_is_noticed(published in any::<u32>(), taken in any::<u32>(), length in any::<u16>()) {
        let (mine, theirs) = (object(), object());
        // SAFETY: as in `pair`; nobody else uses `theirs`, and the offsets lie inside it.
        let mut ring = unsafe {
            theirs.cast::<u32>().write(published);
            theirs.add(64).cast::<u32>().write(taken);
            theirs.add(256).cast::<u16>().write(length);
            Ring::new(mine, theirs)
        };
        let mut buffer = [0; FRAME_MAX];
        let expected = match published {
            0 => Ok(None),
            1..=SLOTS if (14..=FRAME_MAX).contains(&usize::from(length)) => Ok(Some(usize::from(length))),
            _ => Err(Broken),
        };
        prop_assert_eq!(ring.receive(&mut buffer), expected);
        // Nothing was sent, so nothing can have been taken.
        let expected = if taken == 0 { Ok(true) } else if 0u32.wrapping_sub(taken) > SLOTS { Err(Broken) } else { Ok(taken.wrapping_neg() < SLOTS) };
        prop_assert_eq!(ring.send(&[0; 60]), expected);
    }
}
