// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::loopback::{ENDS, Loopback};
use crate::protocol::{
    BACKLOG_MAX, CAN_READ, CAN_WRITE, CONNECTED, ENDED, ERR_ADDRESS, ERR_BUSY, ERR_IN_USE,
    ERR_MALFORMED, ERR_NOT_CONNECTED, ERR_REFUSED, ERR_RESET, ERR_WAIT, LISTENING, NO_DELAY,
    UNCONNECTED, decode_remote,
};

const HERE: [u8; 4] = [127, 0, 0, 1];
const APP: u64 = 0x101;

/// One that listens, and its port.
fn listener(net: &mut Loopback, owner: u64) -> (usize, u16) {
    let id = net.open(owner).unwrap();
    net.bind(id, (HERE, 0), 7).unwrap();
    net.listen(id).unwrap();
    let (address, port) = decode_remote(&net.addresses(id)[0]).unwrap();
    assert_eq!(address, HERE);
    assert!(port >= 0xc007);
    (id, port)
}

/// One that connects, and the end that was accepted for it.
fn pair(net: &mut Loopback) -> (usize, usize) {
    let (server, port) = listener(net, APP);
    let client = net.open(APP).unwrap();
    net.connect(client, (HERE, port), 9).unwrap();
    let accepted = net.first_waiting(server).unwrap();
    net.take(accepted);
    assert_eq!(net.first_waiting(server), Err(ERR_WAIT));
    net.release(server);
    while net.changed().is_some() {}
    (client, accepted)
}

#[test]
fn what_one_end_sends_comes_to_the_other() {
    let mut net = Loopback::new();
    let (a, b) = pair(&mut net);
    let [[own, peer], [there, back]] = [net.addresses(a), net.addresses(b)];
    assert_eq!((own, peer), (back, there));
    assert_eq!(net.receive(b, &mut [0; 9], false), Err(ERR_WAIT));
    assert_eq!(net.state(b).unwrap().can, CAN_WRITE);
    let before = net.state(b).unwrap().came;
    assert_eq!(net.send(a, b"hello"), Ok(5));
    assert_eq!((net.changed(), net.changed()), (Some(b), None));
    let state = net.state(b).unwrap();
    assert_eq!((state.state, state.waiting), (CONNECTED, 5));
    assert_eq!(state.can, CAN_READ | CAN_WRITE);
    assert_ne!(state.came, before);
    let mut out = [0; 9];
    assert_eq!(net.receive(b, &mut out, true), Ok(5));
    assert_eq!(net.receive(b, &mut out[..2], false), Ok(2));
    assert_eq!(net.receive(b, &mut out[2..], false), Ok(3));
    assert_eq!(&out[..5], b"hello");
    assert_eq!(net.send(b, b"back"), Ok(4));
    assert_eq!(net.receive(a, &mut out, false), Ok(4));
}

#[test]
fn a_full_end_makes_the_other_wait_until_it_reads() {
    let mut net = Loopback::new();
    let (a, b) = pair(&mut net);
    let mut sent = 0;
    while let Ok(n) = net.send(a, &[7; 5000]) {
        sent += n;
    }
    assert_eq!(net.send(a, &[7]), Err(ERR_WAIT));
    let full = net.state(a).unwrap();
    assert_eq!((full.can, full.room), (0, 0));
    while net.changed().is_some() {}
    assert_eq!(net.receive(b, &mut [0; 100], false), Ok(100));
    assert_eq!((net.changed(), net.changed()), (Some(a), None));
    let room = net.state(a).unwrap();
    assert_eq!((room.can, room.room), (CAN_WRITE, 100));
    assert_ne!(room.went, full.went);
    // Only the first piece that is read ends a wait.
    assert_eq!(net.receive(b, &mut [0; 100], false), Ok(100));
    assert_eq!(net.changed(), None);
    assert_eq!(sent, 32 * 1024);
}

#[test]
fn each_side_can_say_that_it_is_done() {
    let mut net = Loopback::new();
    let (a, b) = pair(&mut net);
    net.send(a, b"last").unwrap();
    net.finish(a).unwrap();
    assert_eq!(net.send(a, b"x"), Err(ERR_NOT_CONNECTED));
    let mut out = [0; 9];
    assert_eq!(net.receive(b, &mut out, false), Ok(4));
    assert_eq!(net.receive(b, &mut out, false), Ok(0));
    assert_eq!(net.send(b, b"answer"), Ok(6));
    net.finish(b).unwrap();
    assert_eq!(net.state(b).unwrap().state, ENDED);
    assert_eq!(net.state(a).unwrap().reason, 0);
    assert_eq!(net.receive(a, &mut out, false), Ok(6));
    assert_eq!(net.receive(a, &mut out, false), Ok(0));
}

#[test]
fn the_other_end_goes() {
    let mut net = Loopback::new();
    let (a, b) = pair(&mut net);
    net.send(a, b"last").unwrap();
    net.release(a);
    let mut out = [0; 9];
    assert_eq!(net.receive(b, &mut out, false), Ok(4));
    assert_eq!(net.receive(b, &mut out, false), Ok(0));
    assert_eq!(net.send(b, b"x"), Err(ERR_NOT_CONNECTED));

    // Something was not read there.
    let (a, b) = pair(&mut net);
    net.send(a, b"lost").unwrap();
    net.send(b, b"read").unwrap();
    net.release(b);
    assert_eq!(net.changed(), Some(a));
    let state = net.state(a).unwrap();
    assert_eq!((state.state, state.reason), (ENDED, ERR_RESET));
    assert_eq!(net.receive(a, &mut out, false), Ok(4));
    assert_eq!(net.receive(a, &mut out, false), Err(ERR_RESET));
    assert_eq!(net.send(a, b"x"), Err(ERR_RESET));
}

#[test]
fn a_program_reaches_only_itself() {
    let mut net = Loopback::new();
    let (_, port) = listener(&mut net, APP);
    let stranger = net.open(0x202).unwrap();
    assert_eq!(net.connect(stranger, (HERE, port), 1), Err(ERR_REFUSED));
    // It can have the same port, and there it is alone too.
    let (_, same) = listener(&mut net, 0x202);
    assert_eq!(same, port);
    assert_eq!(net.connect(stranger, (HERE, port), 1), Ok(()));
}

#[test]
fn names_and_ports() {
    let mut net = Loopback::new();
    let (server, port) = listener(&mut net, APP);
    let id = net.open(APP).unwrap();
    assert_eq!(net.state(id).unwrap().state, UNCONNECTED);
    assert_eq!(net.bind(id, ([10, 0, 0, 1], 80), 0), Err(ERR_ADDRESS));
    assert_eq!(net.bind(id, (HERE, port), 0), Err(ERR_IN_USE));
    assert_eq!(net.listen(id), Err(ERR_MALFORMED));
    assert_eq!(net.can_leave(id), Some(0));
    net.set_options(id, NO_DELAY).unwrap();
    assert_eq!(net.can_leave(id), Some(NO_DELAY));
    // The same random number gives the next one.
    net.bind(id, (HERE, 0), 7).unwrap();
    assert_eq!(decode_remote(&net.addresses(id)[0]), Some((HERE, port + 1)));
    assert_eq!(net.can_leave(id), None);
    assert_eq!(net.bind(id, (HERE, 0), 7), Err(ERR_MALFORMED));
    assert_eq!(net.connect(id, ([127, 0, 0, 2], port), 0), Err(ERR_REFUSED));
    assert_eq!(net.connect(id, (HERE, port), 0), Ok(()));
    let accepted = net.first_waiting(server).unwrap();
    assert_eq!(net.addresses(accepted), {
        let [own, peer] = net.addresses(id);
        [peer, own]
    });
    // The port is free again when the one that listened is gone, whatever its connections do.
    net.take(accepted);
    net.release(server);
    let again = net.open(APP).unwrap();
    assert_eq!(net.bind(again, (HERE, port), 0), Ok(()));
}

#[test]
fn those_that_wait_come_in_their_order_and_end_with_the_listener() {
    let mut net = Loopback::new();
    let (server, port) = listener(&mut net, APP);
    let mut clients = Vec::new();
    for _ in 0..BACKLOG_MAX {
        let id = net.open(APP).unwrap();
        net.connect(id, (HERE, port), 0).unwrap();
        clients.push(id);
    }
    let late = net.open(APP).unwrap();
    assert_eq!(net.connect(late, (HERE, port), 0), Err(ERR_REFUSED));
    let state = net.state(server).unwrap();
    assert_eq!((state.state, state.can), (LISTENING, CAN_READ));
    assert_eq!(state.waiting, BACKLOG_MAX.into());
    for client in &clients[..3] {
        let accepted = net.first_waiting(server).unwrap();
        net.take(accepted);
        net.send(*client, b"x").unwrap();
        assert_eq!(net.receive(accepted, &mut [0; 2], false), Ok(1));
    }
    net.release(server);
    assert_eq!(net.state(clients[0]).unwrap().state, CONNECTED);
    assert_eq!(net.state(clients[3]).unwrap().reason, ERR_RESET);
}

#[test]
fn one_program_cannot_take_all() {
    let mut net = Loopback::new();
    let mut own = 0;
    while net.open(APP).is_ok() {
        own += 1;
    }
    assert_eq!(own, ENDS / 2);
    assert_eq!(net.open(APP), Err(ERR_BUSY));
    assert!(net.open(0x202).is_ok());
    net.release(0);
    assert!(net.open(APP).is_ok());
}
