// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stack against a small network of its own (a router that is also the DHCP and name
//! server), and the shared memory ring against itself and a hostile peer.

use crate::net_link::{BYTES, Broken, FRAME_MAX, Ring, SLOTS};
use crate::ntp::{self, Answer, Clock, Set, Trouble};
use crate::protocol::*;
use crate::stack::{CLOCK, Link, Outcome, RANDOM, Stack};
use proptest::prelude::*;
use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::*;
use std::collections::VecDeque;
use std::mem::take;
use std::result::Result;

const SEED: [u8; 8] = [7; 8];
pub const MS: u64 = 1_000_000;
pub const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
pub const ROUTER_MAC: EthernetAddress = EthernetAddress([2, 0, 0, 0, 0, 2]);
pub const ROUTER: Ipv4Address = Ipv4Address::new(10, 0, 2, 2);
pub const GIVEN: Ipv4Address = Ipv4Address::new(10, 0, 2, 15);
pub const OUTSIDE: Ipv4Address = Ipv4Address::new(192, 0, 2, 7);

/// The network at the other end of the cable.
pub struct Net {
    pub to_stack: VecDeque<Vec<u8>>,
    pub sent: Vec<Vec<u8>>,
    /// Off: DHCP requests go unanswered.
    dhcp: bool,
    /// What DHCP hands out.
    given: Ipv4Address,
    /// Changes the ping data on the way back.
    corrupt_ping: bool,
    /// DHCP option 42.
    time_servers: Vec<u8>,
    /// What every time server's clock showed at 0; 0: it wants no questions, `None`: silence.
    time: Option<u64>,
    now: u64,
    /// The next answer is a day off.
    wrong_once: bool,
    asked_time: usize,
    asked_names: usize,
    /// From DHCP. Only the last one answers; the others say nothing, or this error.
    pub name_servers: Vec<Ipv4Address>,
    pub name_error: Option<u8>,
    /// Instead: what the silent ones were asked, to answer late.
    pub late: Vec<(Ipv4Address, u16, Vec<u8>)>,
    room: usize,
    /// Frames with TCP, for the machine in `crate::tcp_tests`.
    pub tcp: Vec<Vec<u8>>,
    /// Other datagrams: to whom and which port, from which port, and what.
    pub datagrams: Vec<(Ipv4Address, u16, u16, Vec<u8>)>,
}

impl Net {
    fn new() -> Self {
        Self {
            to_stack: VecDeque::new(),
            sent: vec![],
            dhcp: true,
            given: GIVEN,
            corrupt_ping: false,
            time_servers: vec![],
            time: None,
            now: 0,
            wrong_once: false,
            asked_time: 0,
            asked_names: 0,
            name_servers: vec![ROUTER],
            name_error: None,
            late: vec![],
            room: usize::MAX,
            tcp: vec![],
            datagrams: vec![],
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
        self.udp_from(ROUTER, to, ports, payload);
    }

    pub fn udp_from(
        &mut self,
        from: Ipv4Address,
        to: Ipv4Address,
        ports: (u16, u16),
        payload: &[u8],
    ) {
        let repr = UdpRepr {
            src_port: ports.0,
            dst_port: ports.1,
        };
        let mut bytes = vec![0; 8 + payload.len()];
        repr.emit(
            &mut UdpPacket::new_unchecked(&mut bytes),
            &from.into(),
            &to.into(),
            payload.len(),
            |out| out.copy_from_slice(payload),
            &ChecksumCapabilities::default(),
        );
        self.ip(from, to, IpProtocol::Udp, &bytes);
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
                            53 => self.answer_dns(packet.dst_addr(), udp.src_port(), udp.payload()),
                            123 => self.answer_time(packet.dst_addr(), &udp),
                            port => self.datagrams.push((
                                packet.dst_addr(),
                                port,
                                udp.src_port(),
                                udp.payload().to_vec(),
                            )),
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
                    IpProtocol::Tcp => self.tcp.push(bytes.to_vec()),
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
            dns_servers: Some(self.name_servers.iter().copied().collect()),
            max_size: None,
            lease_duration: Some(3600),
            renew_duration: None,
            rebind_duration: None,
            additional_options: match &self.time_servers[..] {
                [] => &[],
                data => &[DhcpOption { kind: 42, data }],
            },
        };
        let mut out = vec![0; reply.buffer_len()];
        reply
            .emit(&mut DhcpPacket::new_unchecked(&mut out))
            .unwrap();
        self.udp(self.given, (67, 68), &out);
    }

    fn answer_time(&mut self, server: Ipv4Address, udp: &UdpPacket<&[u8]>) {
        self.asked_time += 1;
        assert!(udp.src_port() >= 0xc000);
        let Some(time) = self.time else { return };
        let wrong = if take(&mut self.wrong_once) {
            24 * HOUR
        } else {
            0
        };
        let mut out = time_answer(udp.payload(), time + self.now + wrong);
        if time == 0 {
            out[1] = 0;
        }
        // Somebody else's answer first.
        let mut false_one = time_answer(udp.payload(), 9 * NOON / 8);
        false_one[25] ^= 1;
        for bytes in [false_one, out] {
            self.udp_from(server, GIVEN, (123, udp.src_port()), &bytes);
        }
    }

    /// `toren.test` and the time server have two addresses, every other name none.
    fn answer_dns(&mut self, server: Ipv4Address, port: u16, query: &[u8]) {
        self.asked_names += 1;
        if self.name_servers.last() != Some(&server) {
            if let Some(error) = self.name_error {
                let mut out = query.to_vec();
                (out[2], out[3]) = (0x81, 0x80 | error);
                self.udp_from(server, GIVEN, (53, port), &out);
            } else {
                self.late.push((server, port, query.to_vec()));
            }
            return;
        }
        let known = query.windows(12).any(|w| w == b"\x05toren\x04test\x00")
            || query.windows(16).any(|w| w == b"\x0acloudflare\x03com\x00");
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
        self.udp_from(server, GIVEN, (53, port), &out);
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

/// Random bytes for the tests: others at every time.
pub fn chance(now: u64) -> impl FnMut(&mut [u8; 16]) -> bool {
    move |bytes| {
        bytes.fill(0xa5);
        bytes[..8].copy_from_slice(&now.to_le_bytes());
        true
    }
}

/// Runs the stack on its own timers until `until`, or until a request is done.
pub fn run(
    stack: &mut Stack,
    net: &mut Net,
    now: &mut u64,
    until: u64,
) -> Option<(usize, Result<Outcome, u32>)> {
    loop {
        // A new frame wakes the service, as here.
        while stack.poll(net, *now, &mut chance(*now)) || (!net.to_stack.is_empty() && net.room > 0)
        {
        }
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

pub fn online() -> (Stack, Net, u64) {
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
    assert!(!stack.poll(&mut net, 0, &mut chance(0)));
    assert!(net.sent.is_empty());
    assert_eq!(stack.status().state, NO_CARRIER);
    stack.set_carrier(true);
    let mut now = 0;
    run(&mut stack, &mut net, &mut now, 30_000 * MS);
    assert!(net.sent.len() > 1, "DHCP asks again");
    assert_eq!(stack.status().state, CONFIGURING);
    assert_eq!(stack.ping(ROUTER.octets(), 1000, now), Err(ERR_OFFLINE));
    assert_eq!(stack.resolve(b"toren.test", SEED, now), Err(ERR_OFFLINE));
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
    let slot = stack.resolve(b"toren.test", SEED, now).unwrap();
    let until = now + 20_000 * MS;
    let mut addresses = [[0; 4]; 4];
    addresses[0] = [192, 0, 2, 7];
    addresses[1] = [192, 0, 2, 8];
    assert_eq!(
        run(&mut stack, &mut net, &mut now, until),
        Some((slot, Ok(Outcome::Addresses(addresses, 2))))
    );
    let slot = stack.resolve(b"nowhere.test", SEED, now).unwrap();
    assert_eq!(
        run(&mut stack, &mut net, &mut now, until),
        Some((slot, Err(ERR_NOT_FOUND)))
    );
    let long = [b'a'; NAME_MAX + 1];
    for bad in [&b""[..], b"a b", b"a..b", b"\xc3\xa5.se", b"a\0", &long] {
        assert_eq!(stack.resolve(bad, SEED, now), Err(ERR_MALFORMED), "{bad:?}");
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

/// The machines asked for in the frames sent since `from`.
fn asked_for(net: &Net, from: usize) -> Vec<Ipv4Address> {
    let arp = net.sent[from..].iter().filter_map(|bytes| {
        let frame = EthernetFrame::new_checked(&bytes[..]).unwrap();
        let arp = (frame.ethertype() == EthernetProtocol::Arp).then(|| frame.payload().to_vec())?;
        match ArpRepr::parse(&ArpPacket::new_checked(&arp[..]).unwrap()).unwrap() {
            ArpRepr::EthernetIpv4 {
                operation: ArpOperation::Request,
                target_protocol_addr,
                ..
            } => Some(target_protocol_addr),
            _ => None,
        }
    });
    arp.collect()
}

#[test]
fn a_machine_is_asked_for_once_a_second_however_many_wait() {
    let (mut stack, mut net, mut now) = online();
    let silent = Ipv4Address::new(10, 0, 2, 99);
    let from = net.sent.len();
    for _ in 0..8 {
        stack.ping(silent.octets(), 3000, now).unwrap();
    }
    let until = now + 2_500 * MS;
    assert_eq!(run(&mut stack, &mut net, &mut now, until), None);
    // At 0, 1 and 2 seconds by us, and as often at most by smoltcp.
    let asked = asked_for(&net, from);
    assert!((3..=6).contains(&asked.len()), "{asked:?}");
    assert!(asked.iter().all(|address| *address == silent));
}

#[test]
fn many_silent_machines_do_not_hold_up_the_next() {
    let (mut stack, mut net, mut now) = online();
    // Another network, so that nothing is known about the machines there.
    stack.set_carrier(false);
    stack.set_carrier(true);
    while stack.poll(&mut net, now, &mut chance(now)) || !net.to_stack.is_empty() {}
    for host in 90..97 {
        stack.ping([10, 0, 2, host], 3000, now).unwrap();
    }
    let start = now;
    let slot = stack.ping(ROUTER.octets(), 3000, now).unwrap();
    let until = now + 10_000 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert!(matches!(done, Some((s, Ok(_))) if s == slot), "{done:?}");
    assert!(now - start < 1_100 * MS, "{}", now - start);
}

/// The number and the port of the question about a name in a stack that started with `first`.
fn question(first: u8, seed: [u8; 8], lookups_before: usize) -> (u16, u16) {
    let mut stack = Stack::new(MAC, 1500, [first; RANDOM], 0);
    stack.set_carrier(true);
    let (mut net, mut now) = (Net::new(), 0);
    run(&mut stack, &mut net, &mut now, 5_000 * MS);
    for _ in 0..lookups_before {
        stack.resolve(b"toren.test", SEED, now).unwrap();
        let until = now + 5_000 * MS;
        run(&mut stack, &mut net, &mut now, until)
            .unwrap()
            .1
            .unwrap();
    }
    let from = net.sent.len();
    stack.resolve(b"toren.test", seed, now).unwrap();
    let until = now + 5_000 * MS;
    run(&mut stack, &mut net, &mut now, until)
        .unwrap()
        .1
        .unwrap();
    let mut questions = net.sent[from..].iter().filter_map(|bytes| {
        let frame = EthernetFrame::new_checked(&bytes[..]).unwrap();
        if frame.ethertype() != EthernetProtocol::Ipv4 {
            return None;
        }
        let packet = Ipv4Packet::new_checked(frame.payload()).unwrap();
        let udp = UdpPacket::new_checked(packet.payload()).unwrap();
        let id = u16::from_be_bytes([udp.payload()[0], udp.payload()[1]]);
        (udp.dst_port() == 53).then_some((id, udp.src_port()))
    });
    questions.next_back().unwrap()
}

#[test]
fn a_question_about_a_name_is_as_random_as_its_seed() {
    let seed = [1, 2, 3, 4, 5, 6, 7, 8];
    let one = question(1, seed, 0);
    // Not from the generator that all other packets show numbers of.
    assert_eq!(one, question(2, seed, 0));
    assert_eq!(one, question(1, seed, 3));
    let other = question(1, [8, 7, 6, 5, 4, 3, 2, 1], 0);
    assert!(one.0 != other.0 && one.1 != other.1, "{one:?} {other:?}");
}

#[test]
fn requests_are_limited_and_end_with_the_connection() {
    let (mut stack, mut net, mut now) = online();
    for _ in 0..8 {
        stack.ping([10, 0, 2, 99], 3000, now).unwrap();
    }
    assert_eq!(stack.ping(ROUTER.octets(), 3000, now), Err(ERR_BUSY));
    assert_eq!(stack.resolve(b"toren.test", SEED, now), Err(ERR_BUSY));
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

/// A slow name server's answer to a question that was given up is nobody's answer.
#[test]
fn a_late_name_server_disturbs_nothing() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    let slow = Ipv4Address::new(198, 51, 100, 1);
    net.name_servers = vec![slow, ROUTER];
    run(&mut stack, &mut net, &mut now, 2_000 * MS);
    let first = stack.resolve(b"toren.test", SEED, now).unwrap();
    let until = now + 2_100 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert!(matches!(done, Some((s, Ok(Outcome::Addresses(_, 2)))) if s == first));
    stack.resolve(b"nobody.test", SEED, now).unwrap();
    net.name_servers = vec![slow];
    for (server, port, query) in core::mem::take(&mut net.late) {
        net.answer_dns(server, port, &query);
    }
    net.name_servers.push(ROUTER);
    let until = now + 100 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert!(matches!(done, Some((_, Err(ERR_NOT_FOUND)))), "{done:?}");
}

/// A name server that says it cannot answer (its own way out is broken) is passed over at once.
/// When none can, that is the result.
#[test]
fn a_name_server_that_cannot_answer_is_skipped() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    let far = |last| Ipv4Address::new(198, 51, 100, last);
    net.name_servers = vec![far(1), far(2), far(3)];
    net.name_error = Some(2);
    run(&mut stack, &mut net, &mut now, 2_000 * MS);
    let slot = stack.resolve(b"toren.test", SEED, now).unwrap();
    let until = now + 100 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert!(
        matches!(done, Some((s, Ok(Outcome::Addresses(_, 2)))) if s == slot),
        "{done:?}"
    );
    net.name_servers.push(far(4));
    net.asked_names = 0;
    let slot = stack.resolve(b"toren.test", SEED, now).unwrap();
    let until = now + 100 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert_eq!(done, Some((slot, Err(ERR_NOT_FOUND))));
    assert_eq!(net.asked_names, 3);
}

/// The first name server may be gone; the second one is asked in time, and first from then on.
#[test]
fn a_silent_name_server_is_skipped() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    let far = |last| Ipv4Address::new(198, 51, 100, last);
    net.name_servers = vec![far(1), far(2), far(3)];
    run(&mut stack, &mut net, &mut now, 2_000 * MS);
    for limit in [4_100, 100] {
        let slot = stack.resolve(b"toren.test", SEED, now).unwrap();
        let until = now + limit * MS;
        let done = run(&mut stack, &mut net, &mut now, until);
        assert!(
            matches!(done, Some((s, Ok(Outcome::Addresses(_, 2)))) if s == slot),
            "{done:?}"
        );
    }
    // After a while the network's first one gets a new chance.
    now += 301_000 * MS;
    net.asked_names = 0;
    stack.resolve(b"toren.test", SEED, now).unwrap();
    let until = now + 4_100 * MS;
    assert!(run(&mut stack, &mut net, &mut now, until).is_some());
    assert!(net.asked_names >= 3);
    // Nobody answers: it still ends in time, with nothing left behind.
    net.name_servers.push(far(4));
    let slot = stack.resolve(b"toren.test", SEED, now).unwrap();
    let until = now + 10_100 * MS;
    let done = run(&mut stack, &mut net, &mut now, until);
    assert_eq!(done, Some((slot, Err(ERR_TIMEOUT))));
    assert_eq!(stack.unanswered_lookup(), Some(0));
    assert_eq!(stack.unanswered_lookup(), None);
}

/// The silent one saw the first question: from that it must not know the next one's number and
/// port, which come from new random bytes. Without any, it is not asked.
#[test]
fn a_skipped_name_server_cannot_foresee_the_next_question() {
    let questions = |random: &mut dyn FnMut(&mut [u8; 16]) -> bool| {
        let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
        let far = |last| Ipv4Address::new(198, 51, 100, last);
        net.name_servers = vec![far(1), far(2), far(3)];
        run(&mut stack, &mut net, &mut now, 2_000 * MS);
        stack.resolve(b"toren.test", SEED, now).unwrap();
        for _ in 0..30 {
            while stack.poll(&mut net, now, random) || !net.to_stack.is_empty() {}
            now += 100 * MS;
        }
        let of = |server| {
            let mut late = net.late.iter().filter(|(to, ..)| *to == server);
            late.next()
                .map(|(_, port, query)| (*port, [query[0], query[1]]))
        };
        (of(far(1)).unwrap(), of(far(2)))
    };
    let (first, second) = questions(&mut |bytes| {
        bytes.fill(1);
        true
    });
    let (same, other) = questions(&mut |bytes| {
        bytes.fill(2);
        true
    });
    assert_eq!(first, same);
    let (second, other) = (second.unwrap(), other.unwrap());
    assert!(second.0 != other.0 && second.1 != other.1);
    assert!(first.0 != second.0 && first.1 != second.1);
    assert_eq!(questions(&mut |_| false), (first, None));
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
            stack.poll(&mut net, now, &mut chance(now));
            while stack.finished(now).is_some() {}
            let _ = stack.resolve(b"toren.test", SEED, now);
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

/// 2026-12-23 13:00:00, as nanoseconds since 1970 and as an NTP time stamp.
const NOON: u64 = 1_798_030_800 * 1_000_000_000;

fn stamp(unix_ns: u64) -> [u8; 8] {
    let seconds = (unix_ns / 1_000_000_000 + 2_208_988_800) as u32;
    let fraction = ((unix_ns % 1_000_000_000) << 32) / 1_000_000_000;
    (u64::from(seconds) << 32 | fraction).to_be_bytes()
}

/// A good answer from a server whose clock shows `time`.
fn time_answer(question: &[u8], time: u64) -> Vec<u8> {
    let mut out = vec![0; ntp::PACKET];
    out[0] = 4 << 3 | 4;
    out[1] = 2;
    out[24..32].copy_from_slice(&question[40..48]);
    out[32..40].copy_from_slice(&stamp(time));
    out[40..48].copy_from_slice(&stamp(time));
    out
}

#[test]
fn a_time_answer_is_read_and_checked() {
    let nonce = [1, 2, 3, 4, 5, 6, 7, 8];
    let question = ntp::question(nonce);
    assert_eq!(question[0], 0x23);
    let good = time_answer(&question, NOON);
    let read = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = good.clone();
        change(&mut bytes);
        ntp::answer(&bytes, nonce, 40 * MS)
    };
    // Half of the round trip has passed since the server wrote it.
    assert_eq!(read(&|_| ()), Some(Answer::Time(NOON + 20 * MS)));
    // The server had the question for 30 ms.
    let slow = |b: &mut Vec<u8>| b[40..48].copy_from_slice(&stamp(NOON + 30 * MS));
    let Some(Answer::Time(time)) = read(&slow) else {
        panic!("no time")
    };
    assert!(time.abs_diff(NOON + 35 * MS) < 10);
    // Not an answer to this question, or not an answer.
    assert_eq!(read(&|b| b[24] ^= 1), None);
    assert_eq!(read(&|b| b[0] = 4 << 3 | 3), None);
    assert_eq!(read(&|b| b[0] = 4 << 3 | 5), None);
    assert_eq!(read(&|b| b[0] = 1 << 3 | 4), None);
    assert_eq!(read(&|b| b.truncate(47)), None);
    // An answer, but no time to go by.
    assert_eq!(read(&|b| b[1] = 0), Some(Answer::Refused));
    assert_eq!(read(&|b| b[1] = 16), Some(Answer::Unfit));
    assert_eq!(read(&|b| b[0] |= 3 << 6), Some(Answer::Unfit));
    assert_eq!(read(&|b| b[9] = 2), Some(Answer::Unfit));
    assert_eq!(read(&|b| b[40..48].fill(0)), Some(Answer::Unfit));
    // After NTP's seconds have started over (2036-02-07 06:28:16).
    let later = 2_085_978_496 * 1_000_000_000 + 5_000_000_000;
    let after = |b: &mut Vec<u8>| {
        b[32..40].copy_from_slice(&stamp(later));
        b[40..48].copy_from_slice(&stamp(later));
    };
    assert_eq!(read(&after), Some(Answer::Time(later + 20 * MS)));
}

/// Runs the stack and the clock until `until`; what the clock was set to, and when.
fn run_clock(
    stack: &mut Stack,
    net: &mut Net,
    clock: &mut Clock,
    now: &mut u64,
    until: u64,
) -> Vec<Set> {
    let mut sets = vec![];
    let mut byte = 0u8;
    let mut random = |bytes: &mut [u8; 16]| {
        byte = byte.wrapping_add(1);
        bytes.fill(byte);
        true
    };
    while *now < until {
        while stack.poll(net, *now, &mut chance(*now)) || !net.to_stack.is_empty() {}
        while let Some((slot, result)) = stack.finished(*now) {
            assert_eq!(slot, CLOCK);
            sets.extend(clock.finished(stack, result, *now, &mut random));
        }
        clock.poll(stack, *now, &mut random);
        let next = [stack.next_poll(*now), clock.next_poll()];
        let next = next.into_iter().flatten().min().unwrap_or(until);
        *now = next.max(*now + MS).min(until);
        net.now = *now;
    }
    sets
}

const HOUR: u64 = 3600 * 1000 * MS;

#[test]
fn the_networks_own_time_server_sets_the_clock() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    // An address no machine can have is left out.
    net.time_servers = vec![0, 0, 0, 0, 10, 0, 0, 1];
    net.time = Some(NOON);
    let mut clock = Clock::default();
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, HOUR);
    assert_eq!(stack.time_servers(), [[10, 0, 0, 1]]);
    assert_eq!(sets.len(), 1);
    assert!(sets[0].unix_ns.abs_diff(NOON + sets[0].at) < 10 * MS);
    assert_eq!((net.asked_time, net.asked_names), (1, 0));
    // And again after four to six hours.
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, 7 * HOUR);
    assert_eq!(sets.len(), 1);
    assert_eq!(net.asked_time, 2);
}

#[test]
fn without_one_the_named_server_is_asked() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    net.time = Some(NOON);
    let mut clock = Clock::default();
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, HOUR);
    assert_eq!((sets.len(), net.asked_time, net.asked_names), (1, 1, 1));
}

#[test]
fn silent_time_servers_are_asked_less_and_less() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    net.time_servers = ROUTER.octets().to_vec();
    let mut clock = Clock::default();
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, 24 * HOUR);
    assert_eq!(sets, []);
    // The log gets the reason, once.
    assert_eq!(clock.trouble(), Some(Trouble::NoAnswer));
    assert_eq!(clock.trouble(), None);
    // Both, about once an hour in the end.
    assert!((40..=70).contains(&net.asked_time), "{}", net.asked_time);
}

#[test]
fn a_server_that_wants_no_questions_gets_none() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    net.time_servers = ROUTER.octets().to_vec();
    net.time = Some(0);
    let mut clock = Clock::default();
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, 23 * HOUR);
    assert_eq!(sets, []);
    assert_eq!(clock.trouble(), Some(Trouble::Refused));
    // The network's and the named one, once each.
    assert_eq!(net.asked_time, 2);
}

#[test]
fn a_large_change_needs_a_second_answer() {
    let (mut stack, mut net, mut now) = (stack(), Net::new(), 0);
    net.time_servers = ROUTER.octets().to_vec();
    net.time = Some(NOON);
    let mut clock = Clock::default();
    run_clock(&mut stack, &mut net, &mut clock, &mut now, HOUR);
    // One answer that is a day off, and then right ones again: nothing happens.
    net.wrong_once = true;
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, 7 * HOUR);
    assert!(
        sets.iter()
            .all(|s| s.unix_ns.abs_diff(NOON + s.at) < 10 * MS)
    );
    assert_eq!(net.asked_time, 3);
    // Every answer says so: it is true.
    net.time = Some(NOON + 24 * HOUR);
    let sets = run_clock(&mut stack, &mut net, &mut clock, &mut now, 14 * HOUR);
    assert!(!sets.is_empty());
    assert!(
        sets.iter()
            .all(|s| s.unix_ns.abs_diff(NOON + 24 * HOUR + s.at) < 10 * MS)
    );
}

proptest! {
    #[test]
    fn no_packet_makes_the_time_code_fail(
        bytes in proptest::collection::vec(any::<u8>(), 0..64), round_trip: u64,
    ) {
        let mut nonce = [0; 8];
        if let Some(echo) = bytes.get(24..32) {
            nonce.copy_from_slice(echo);
        }
        let _ = ntp::answer(&bytes, nonce, round_trip);
    }
}
