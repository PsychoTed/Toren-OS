// SPDX-License-Identifier: MIT OR Apache-2.0
//! Questions to name servers that a program wrote itself (`LOOKUP`, ADR-0053): checked before they
//! go out, and matched with their answers.

use alloc::vec::Vec;

pub const PORT: u16 = 53;
const HEAD: usize = 12;
/// The record with which a question says how long the answer may be (EDNS, RFC 6891).
const OPT: [u8; 3] = [0, 0, 41];
/// Longer answers come in pieces, which `net-service` does not put together. The value of
/// the DNS flag day 2020.
const ANSWER_MAX: u16 = 1232;

pub struct Question {
    /// As it goes out, with a number of ours.
    bytes: Vec<u8>,
    /// The program's own number.
    number: [u8; 2],
    /// Where the name with its type and class ends.
    end: usize,
}

/// Where the first question in `message` ends. A name there has no reason to point elsewhere.
fn end(message: &[u8]) -> Option<usize> {
    let mut at = HEAD;
    loop {
        match *message.get(at)? {
            0 => break,
            length @ 1..=63 => at += 1 + usize::from(length),
            _ => return None,
        }
    }
    // The zero, the type and the class; a name has at most 255 bytes.
    let end = at + 5;
    (at + 1 - HEAD <= 255 && end <= message.len()).then_some(end)
}

impl Question {
    /// `None` for what is not one plain question about a name.
    pub fn new(message: &[u8]) -> Option<Self> {
        let end = end(message)?;
        // One question, no answers, and at most one additional record. Not an answer, and of the
        // ordinary kind.
        let plain = message[2] & 0xf8 == 0
            && message[4..10] == [0, 1, 0, 0, 0, 0]
            && message[10] == 0
            && message[11] <= 1;
        if !plain || (message[11] == 0) != (message.len() == end) {
            return None;
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(message.len()).ok()?;
        bytes.extend_from_slice(message);
        if let Some([a, b, c, high, low]) = bytes.get_mut(end..end + 5)
            && [*a, *b, *c] == OPT
        {
            let most = u16::from_be_bytes([*high, *low]).min(ANSWER_MAX);
            [*high, *low] = most.to_be_bytes();
        }
        Some(Self {
            number: [message[0], message[1]],
            bytes,
            end,
        })
    }

    /// The message to send. `number` must be random: a stranger would have to guess it.
    pub fn ask(&mut self, number: [u8; 2]) -> &[u8] {
        self.bytes[..2].copy_from_slice(&number);
        &self.bytes
    }

    /// The message once more, for a lost one.
    pub fn again(&self) -> &[u8] {
        &self.bytes
    }

    /// The answer as the program expects it, `None` when `message` does not answer this question.
    pub fn answer(&self, message: &[u8]) -> Option<Vec<u8>> {
        let question = &self.bytes[HEAD..self.end];
        let fits = message.get(..2)? == &self.bytes[..2]
            && message.get(2)? & 0x80 != 0
            && message.get(HEAD..self.end)?.eq_ignore_ascii_case(question);
        if !fits {
            return None;
        }
        let mut answer = Vec::new();
        answer.try_reserve_exact(message.len()).ok()?;
        answer.extend_from_slice(message);
        answer[..2].copy_from_slice(&self.number);
        Some(answer)
    }
}
