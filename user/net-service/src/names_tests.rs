// SPDX-License-Identifier: MIT OR Apache-2.0
//! Programs' own questions about names, against the network of `crate::tests`.

use crate::names::Question;
use crate::protocol::*;
use crate::stack::{REQUESTS, Socket, Stack};
use crate::tests::{GIVEN, MS, Net, ROUTER, online, run};
use proptest::prelude::*;
use smoltcp::wire::Ipv4Address;

const NAME: &[u8] = b"\x05toren\x04test\x00";
const RANDOM: [u8; 4] = [0xa1, 0xb2, 7, 0];

/// A question for an address (IPv6: 28), with the number 1, 2.
fn question(name: &[u8], kind: u8) -> Vec<u8> {
    [
        &[1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0],
        name,
        &[0, kind, 0, 1],
    ]
    .concat()
}

/// The same, able to take answers of 4096 bytes.
fn extended() -> Vec<u8> {
    let mut out = question(NAME, 28);
    out[11] = 1;
    out.extend([0, 0, 41, 0x10, 0, 0, 0, 0, 0, 0, 0]);
    out
}

/// Whom the program asks: nobody has to be there.
const HERE: ([u8; 4], u16) = ([127, 0, 0, 53], NAME_PORT);

fn open(stack: &mut Stack, owner: u64) -> Socket {
    stack.open(UDP, owner, [3, 3]).unwrap()
}

fn ask(stack: &mut Stack, id: Socket, message: &[u8], now: u64) -> Result<usize, u32> {
    let whole = [&encode_remote(HERE.0, HERE.1)[..], message].concat();
    stack.send(id, &whole, RANDOM, now)
}

/// The answer that `id` has after so many milliseconds.
fn wait(stack: &mut Stack, id: Socket, net: &mut Net, now: &mut u64, ms: u64) -> Option<Vec<u8>> {
    let until = *now + ms * MS;
    assert_eq!(run(stack, net, now, until), None);
    let mut out = vec![0; DATA_MAX];
    match stack.receive(id, &mut out, false) {
        Ok(count) => {
            let (from, answer) = out[..count].split_at(REMOTE_BYTES);
            assert_eq!(decode_remote(from), Some(HERE));
            assert_eq!(stack.changed(), Some(id));
            Some(answer.to_vec())
        }
        Err(code) => {
            assert_eq!(code, ERR_WAIT);
            None
        }
    }
}

#[test]
fn a_question_goes_out_with_other_numbers_and_the_answer_comes_back_whole() {
    let (mut stack, mut net, mut now) = online();
    let id = open(&mut stack, 0);
    ask(&mut stack, id, &extended(), now).unwrap();
    let answer = wait(&mut stack, id, &mut net, &mut now, 100).unwrap();
    assert_eq!(&answer[..2], [1, 2]);
    assert!(answer.len() > extended().len());
    let sent = net.sent.last().unwrap();
    let (port, message) = (&sent[34..36], &sent[42..]);
    assert_eq!((port, &message[..2]), (&[0xc0, 7][..], &[0xa1, 0xb2][..]));
    // Room for an answer that fits in one packet.
    assert_eq!(message[message.len() - 8..][..2], 1232u16.to_be_bytes());
    assert_eq!(&message[2..31], &extended()[2..31]);
    // A name that does not exist is an answer, and not an error.
    let nobody = question(b"\x06nobody\x04test\x00", 1);
    ask(&mut stack, id, &nobody, now).unwrap();
    let answer = wait(&mut stack, id, &mut net, &mut now, 100).unwrap();
    assert_eq!(answer[3] & 15, 3);
}

#[test]
fn only_a_plain_question_goes_out() {
    let (mut stack, _, now) = online();
    let id = open(&mut stack, 0);
    let good = question(NAME, 1);
    let change = |at: usize, value| {
        let mut bad = good.clone();
        bad[at] = value;
        bad
    };
    let long = [&[63; 64][..]; 4].concat();
    let bad = vec![
        vec![],
        good[..good.len() - 1].to_vec(),
        [&good[..], b"x"].concat(),
        change(2, 0x81),  // an answer
        change(2, 0x28),  // an update
        change(5, 2),     // two questions
        change(7, 1),     // with an answer
        change(11, 1),    // the additional record is not there
        change(12, 0xc0), // a name somewhere else
        change(12, 60),   // a name past the end
        question(&[&long[..], &[0]].concat(), 1),
    ];
    for bad in bad {
        assert_eq!(
            ask(&mut stack, id, &bad, now),
            Err(ERR_MALFORMED),
            "{bad:?}"
        );
    }
    let huge = [0; QUESTION_MAX + 1];
    assert_eq!(ask(&mut stack, id, &huge, now), Err(ERR_TOO_LONG));
    let home = open(&mut stack, 1 << 8 | rights::LOCAL);
    assert_eq!(ask(&mut stack, home, &good, now), Err(ERR_RIGHT));
    stack.set_carrier(false);
    assert_eq!(ask(&mut stack, id, &good, now), Err(ERR_OFFLINE));
}

#[test]
fn a_strangers_answer_does_not_count() {
    let (mut stack, mut net, mut now) = online();
    let id = open(&mut stack, 0);
    net.name_servers = vec![];
    ask(&mut stack, id, &question(NAME, 1), now).unwrap();
    assert_eq!(wait(&mut stack, id, &mut net, &mut now, 100), None);
    let (_, port, asked) = net.late.pop().unwrap();
    let mut answer = asked.clone();
    answer[2] |= 0x80;
    let mut guess = answer.clone();
    guess[0] ^= 1;
    let mut other = answer.clone();
    other[13] = b'x';
    let stranger = Ipv4Address::new(10, 0, 2, 3);
    net.udp_from(stranger, GIVEN, (53, port), &answer);
    net.udp_from(ROUTER, GIVEN, (54, port), &answer);
    for wrong in [&guess, &other, &asked, &answer[..11].to_vec()] {
        net.udp_from(ROUTER, GIVEN, (53, port), wrong);
    }
    assert_eq!(wait(&mut stack, id, &mut net, &mut now, 100), None);
    net.udp_from(ROUTER, GIVEN, (53, port), &answer);
    let mut own = answer.clone();
    own[..2].copy_from_slice(&[1, 2]);
    assert_eq!(wait(&mut stack, id, &mut net, &mut now, 100), Some(own));
}

#[test]
fn a_silent_name_server_is_asked_again_and_then_the_next_one() {
    let (mut stack, mut net, mut now) = online();
    let id = open(&mut stack, 0);
    let far = |last| Ipv4Address::new(198, 51, 100, last);
    stack.set_carrier(false);
    stack.set_carrier(true);
    net.name_servers = vec![far(1), far(2)];
    run(&mut stack, &mut net, &mut now, 2_000 * MS);
    let until = now + 100 * MS;
    run(&mut stack, &mut net, &mut now, until);
    ask(&mut stack, id, &question(NAME, 1), now).unwrap();
    let answer = wait(&mut stack, id, &mut net, &mut now, 2_100);
    assert!(answer.is_some());
    // Twice the same to the first one, and something new to the second.
    assert_eq!(net.late.len(), 2);
    assert_eq!(net.late[0], net.late[1]);
    let mut questions = net.sent.iter().filter(|frame| frame.len() > 42);
    let last = questions.next_back().unwrap();
    assert_ne!(last[34..36], net.late[0].1.to_be_bytes());
    assert_ne!(last[42..44], net.late[0].2[..2]);
    // One that says it cannot is passed over at once.
    net.name_servers = vec![far(2), far(1)];
    net.name_error = Some(2);
    ask(&mut stack, id, &question(NAME, 1), now).unwrap();
    assert!(wait(&mut stack, id, &mut net, &mut now, 50).is_some_and(|a| a[3] & 15 == 0));
}

#[test]
fn without_any_answer_it_ends_and_leaves_nothing_behind() {
    let (mut stack, mut net, mut now) = online();
    net.name_servers = vec![];
    let programs = [1, 2, 3].map(|n| open(&mut stack, n << 8 | rights::CONNECT));
    for _ in 0..3 {
        // One program can have half of the places, and what finds no place is lost.
        for id in programs {
            for _ in 0..REQUESTS {
                assert!(ask(&mut stack, id, &question(NAME, 1), now).is_ok());
            }
        }
        net.late.clear();
        assert_eq!(wait(&mut stack, programs[0], &mut net, &mut now, 900), None);
        assert_eq!(net.late.len(), REQUESTS);
        assert_eq!(stack.unanswered_lookup(), None);
        assert_eq!(
            wait(&mut stack, programs[0], &mut net, &mut now, 9_200),
            None
        );
        assert_eq!(stack.unanswered_lookup(), Some(0));
    }
}

#[test]
fn an_answer_does_not_come_to_the_next_owner_of_the_socket() {
    let (mut stack, mut net, mut now) = online();
    let id = open(&mut stack, 0);
    ask(&mut stack, id, &question(NAME, 1), now).unwrap();
    stack.release(id, now);
    let until = now + MS;
    net.name_servers = vec![];
    run(&mut stack, &mut net, &mut now, until);
    let next = open(&mut stack, 0);
    assert_eq!(next, id);
    net.name_servers = vec![ROUTER];
    assert_eq!(wait(&mut stack, next, &mut net, &mut now, 3_000), None);
}

proptest! {
    #[test]
    fn no_message_makes_it_fail(
        mut message in proptest::collection::vec(any::<u8>(), 0..80),
        plain in any::<bool>(),
        answer in proptest::collection::vec(any::<u8>(), 0..80),
    ) {
        if plain && message.len() >= 12 {
            message[..12].copy_from_slice(&question(&[], 1)[..12]);
        }
        if let Some(question) = Question::new(&message) {
            let _ = question.answer(&answer);
        }
    }
}
