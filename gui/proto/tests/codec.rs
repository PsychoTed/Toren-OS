// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::DecodeError;
use proptest::prelude::*;
use toren_gui_proto::{Damage, Event, Key, MAX_ENCODED, Message};

proptest! {
    #[test]
    fn all_operations_roundtrip_and_reject_every_truncation(
        generation in any::<u64>(), frame in 1u64..=u64::MAX, buffer in 1u64..=u64::MAX,
        time in any::<u64>(), x in 0u32..100_000, y in 0u32..100_000,
        width in 1u32..10_000, height in 1u32..10_000,
    ) {
        for event in [
            Event::Connect, Event::Connected, Event::Configure { width, height }, Event::DrawNext,
            Event::Hidden, Event::Submit { frame, buffer, damage: Damage { x, y, width, height } },
            Event::Presented { frame, monotonic_ns: time }, Event::Discarded { frame },
            Event::Released { frame }, Event::Input(Key::Tab), Event::Input(Key::ShiftTab),
            Event::Input(Key::Enter), Event::Input(Key::Space), Event::PeerLost, Event::Reconnect,
            Event::ClientBudgetAvailable,
        ] {
            let message = Message { generation, event };
            let mut bytes = [0; MAX_ENCODED];
            let size = message.encode(&mut bytes).unwrap();
            prop_assert_eq!(Message::decode(&bytes[..size]), Ok(message));
            for end in 0..size {
                prop_assert!(Message::decode(&bytes[..end]).is_err());
            }
        }
    }

    #[test]
    fn any_unknown_opcode_is_rejected(op in prop_oneof![Just(0u32), 14u32..=u32::MAX]) {
        let mut bytes = [0; MAX_ENCODED];
        let size = Message { generation: 1, event: Event::DrawNext }.encode(&mut bytes).unwrap();
        bytes[8..12].copy_from_slice(&op.to_le_bytes());
        prop_assert_eq!(Message::decode(&bytes[..size]), Err(DecodeError::Operation));
    }

    #[test]
    fn arbitrary_messages_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..160)) {
        let _ = Message::decode(&bytes);
    }
}

#[test]
fn submit_rejects_reserved_attachment_and_padding() {
    let message = Message {
        generation: 3,
        event: Event::Submit {
            frame: 4,
            buffer: 5,
            damage: Damage {
                x: 0,
                y: 1,
                width: 2,
                height: 3,
            },
        },
    };
    let mut bytes = [0; MAX_ENCODED];
    let len = message.encode(&mut bytes).unwrap();
    for offset in [40, 64] {
        let mut damaged = bytes;
        damaged[offset] = 1;
        assert_eq!(Message::decode(&damaged[..len]), Err(DecodeError::Value));
    }
}
