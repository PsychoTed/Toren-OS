// SPDX-License-Identifier: MIT OR Apache-2.0
//! Programs' own questions about names, against the network of `crate::tests`.

use crate::names::Question;
use crate::protocol::*;
use crate::stack::{Outcome, Stack};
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

fn wait(stack: &mut Stack, net: &mut Net, now: &mut u64, ms: u64) -> Option<Result<Vec<u8>, u32>> {
    let until = *now + ms * MS;
    let (_, result) = run(stack, net, now, until)?;
    Some(result.map(|outcome| match outcome {
        Outcome::Message(message) => message,
        other => panic!("{other:?}"),
    }))
}

#[test]
fn a_question_goes_out_with_other_numbers_and_the_answer_comes_back_whole() {
    let (mut stack, mut net, mut now) = online();
    stack.lookup(&extended(), RANDOM, now).unwrap();
    let answer = wait(&mut stack, &mut net, &mut now, 100).unwrap().unwrap();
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
    stack.lookup(&nobody, RANDOM, now).unwrap();
    let answer = wait(&mut stack, &mut net, &mut now, 100).unwrap().unwrap();
    assert_eq!(answer[3] & 15, 3);
}

#[test]
fn only_a_plain_question_goes_out() {
    let (mut stack, mut net, now) = online();
    let good = question(NAME, 1);
    let change = |at: usize, value| {
        let mut bad = good.clone();
        bad[at] = value;
        bad
    };
    let long = [&[63; 64][..]; 4].concat();
    let mut bad = vec![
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
    let mut huge = extended();
    huge.resize(LOOKUP_MAX + 1, 0);
    bad.push(huge);
    for bad in bad {
        assert_eq!(
            stack.lookup(&bad, RANDOM, now),
            Err(ERR_MALFORMED),
            "{bad:?}"
        );
    }
    net.sent.clear();
    stack.set_carrier(false);
    assert_eq!(stack.lookup(&good, RANDOM, now), Err(ERR_OFFLINE));
}

#[test]
fn a_strangers_answer_does_not_count() {
    let (mut stack, mut net, mut now) = online();
    net.name_servers = vec![];
    stack.lookup(&question(NAME, 1), RANDOM, now).unwrap();
    assert_eq!(wait(&mut stack, &mut net, &mut now, 100), None);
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
    assert_eq!(wait(&mut stack, &mut net, &mut now, 100), None);
    net.udp_from(ROUTER, GIVEN, (53, port), &answer);
    let mut own = answer.clone();
    own[..2].copy_from_slice(&[1, 2]);
    assert_eq!(wait(&mut stack, &mut net, &mut now, 100), Some(Ok(own)));
}

#[test]
fn a_silent_name_server_is_asked_again_and_then_the_next_one() {
    let (mut stack, mut net, mut now) = online();
    let far = |last| Ipv4Address::new(198, 51, 100, last);
    stack.set_carrier(false);
    stack.set_carrier(true);
    net.name_servers = vec![far(1), far(2)];
    run(&mut stack, &mut net, &mut now, 2_000 * MS);
    let until = now + 100 * MS;
    run(&mut stack, &mut net, &mut now, until);
    stack.lookup(&question(NAME, 1), RANDOM, now).unwrap();
    let answer = wait(&mut stack, &mut net, &mut now, 2_100);
    assert!(matches!(answer, Some(Ok(_))), "{answer:?}");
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
    stack.lookup(&question(NAME, 1), RANDOM, now).unwrap();
    assert!(matches!(wait(&mut stack, &mut net, &mut now, 50), Some(Ok(a)) if a[3] & 15 == 0));
}

#[test]
fn without_any_answer_it_ends_and_leaves_nothing_behind() {
    let (mut stack, mut net, mut now) = online();
    net.name_servers = vec![];
    for _ in 0..3 {
        for _ in 0..crate::stack::REQUESTS {
            stack.lookup(&question(NAME, 1), RANDOM, now).unwrap();
        }
        assert_eq!(stack.lookup(&question(NAME, 1), RANDOM, now), Err(ERR_BUSY));
        for _ in 0..crate::stack::REQUESTS {
            let end = wait(&mut stack, &mut net, &mut now, 10_100);
            assert_eq!(end, Some(Err(ERR_TIMEOUT)));
        }
    }
    assert_eq!(stack.unanswered_lookup(), Some(0));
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
