// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::DecodeError;
use proptest::prelude::*;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Damage, Key, MAX_ENCODED,
    Output, Rejection,
};

proptest! {
    #[test]
    fn all_operations_roundtrip_and_reject_every_truncation(
        generation in any::<u64>(), frame in 1u64..=u64::MAX, buffer in 1u64..=u64::MAX,
        time in any::<u64>(), x in 0u32..100_000, y in 0u32..100_000,
        width in 1u32..10_000, height in 1u32..10_000,
    ) {
        for event in [
            ClientEvent::Connect, ClientEvent::NextEvent, ClientEvent::RegisterBuffer { buffer },
            ClientEvent::GetOutput { index: x },
            ClientEvent::Submit { frame, buffer, damage: Damage { x, y, width, height } },
        ] {
            let message = ClientMessage { generation, event };
            let mut bytes = [0; MAX_ENCODED];
            let size = message.encode(&mut bytes).unwrap();
            prop_assert_eq!(ClientMessage::decode(&bytes[..size]), Ok(message));
            prop_assert_eq!(CompositorMessage::decode(&bytes[..size]), Err(DecodeError::Operation));
            for end in 0..size {
                prop_assert!(ClientMessage::decode(&bytes[..end]).is_err());
            }
        }
        for event in [
            CompositorEvent::Connected, CompositorEvent::Configure { width, height }, CompositorEvent::DrawNext,
            CompositorEvent::Output { index: x, output: Some(Output { id: buffer, x: -(x as i32), y: y as i32, width, height }) },
            CompositorEvent::Output { index: x, output: None },
            CompositorEvent::Hidden, CompositorEvent::Presented { frame, monotonic_ns: time },
            CompositorEvent::Discarded { frame }, CompositorEvent::Released { frame },
            CompositorEvent::Input(Key::Tab), CompositorEvent::Input(Key::ShiftTab),
            CompositorEvent::Input(Key::Enter), CompositorEvent::Input(Key::Space),
            CompositorEvent::ClientBudgetAvailable, CompositorEvent::BufferRegistered { buffer },
            CompositorEvent::Rejected(Rejection::Malformed), CompositorEvent::Rejected(Rejection::Session),
            CompositorEvent::Rejected(Rejection::BufferBudget), CompositorEvent::Rejected(Rejection::UnknownBuffer),
            CompositorEvent::Rejected(Rejection::NoEvent), CompositorEvent::Rejected(Rejection::PixelTransportUnavailable),
        ] {
            let message = CompositorMessage { generation, event };
            let mut bytes = [0; MAX_ENCODED];
            let size = message.encode(&mut bytes).unwrap();
            prop_assert_eq!(CompositorMessage::decode(&bytes[..size]), Ok(message));
            prop_assert_eq!(ClientMessage::decode(&bytes[..size]), Err(DecodeError::Operation));
            for end in 0..size {
                prop_assert!(CompositorMessage::decode(&bytes[..end]).is_err());
            }
        }
    }

    #[test]
    fn any_unknown_opcode_is_rejected(op in prop_oneof![Just(0u32), 11u32..=12, 18u32..=u32::MAX]) {
        let mut bytes = [0; MAX_ENCODED];
        let size = CompositorMessage { generation: 1, event: CompositorEvent::DrawNext }.encode(&mut bytes).unwrap();
        bytes[8..12].copy_from_slice(&op.to_le_bytes());
        prop_assert_eq!(ClientMessage::decode(&bytes[..size]), Err(DecodeError::Operation));
        prop_assert_eq!(CompositorMessage::decode(&bytes[..size]), Err(DecodeError::Operation));
    }

    #[test]
    fn arbitrary_messages_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..160)) {
        let _ = ClientMessage::decode(&bytes);
        let _ = CompositorMessage::decode(&bytes);
    }
}

#[test]
fn submit_rejects_reserved_attachment_and_padding() {
    let message = ClientMessage {
        generation: 3,
        event: ClientEvent::Submit {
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
        assert_eq!(
            ClientMessage::decode(&damaged[..len]),
            Err(DecodeError::Value)
        );
    }
}

#[test]
fn output_enumeration_requires_protocol_version_three() {
    let request = ClientMessage {
        generation: 1,
        event: ClientEvent::GetOutput { index: 0 },
    };
    let reply = CompositorMessage {
        generation: 1,
        event: CompositorEvent::Output {
            index: 0,
            output: None,
        },
    };
    let mut bytes = [0; MAX_ENCODED];
    let len = request.encode(&mut bytes).unwrap();
    assert_eq!(&bytes[6..8], &3u16.to_le_bytes());
    bytes[6..8].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        ClientMessage::decode(&bytes[..len]),
        Err(DecodeError::Version)
    );
    let len = reply.encode(&mut bytes).unwrap();
    assert_eq!(&bytes[6..8], &3u16.to_le_bytes());
    bytes[6..8].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        CompositorMessage::decode(&bytes[..len]),
        Err(DecodeError::Version)
    );
}
