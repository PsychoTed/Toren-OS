// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::DecodeError;
use proptest::prelude::*;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CloseDecision, CompositorEvent, CompositorMessage, Damage, Key,
    MAX_ENCODED, Output, PointerButton, PointerEvent, Rejection, VERSION, WindowState,
};

#[test]
fn keyboard_events_roundtrip_and_reject_invalid_codes_and_flags() {
    let mut bytes = [0; MAX_ENCODED];
    for (code, pressed) in [(0x1e, true), (0x14b, false), (0, false)] {
        let message = CompositorMessage {
            generation: 1,
            event: CompositorEvent::KeyInput { code, pressed },
        };
        let len = message.encode(&mut bytes).unwrap();
        assert_eq!(CompositorMessage::decode(&bytes[..len]), Ok(message));
        bytes[len - 8] = 2;
        assert_eq!(
            CompositorMessage::decode(&bytes[..len]),
            Err(DecodeError::Value)
        );
    }
    for (code, pressed) in [(0, true), (0x100, false), (0x80, false)] {
        let message = CompositorMessage {
            generation: 1,
            event: CompositorEvent::KeyInput { code, pressed },
        };
        assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    }
}

proptest! {
    #[test]
    fn all_operations_roundtrip_and_reject_every_truncation(
        generation in any::<u64>(), frame in 1u64..=u64::MAX, buffer in 1u64..=u64::MAX,
        time in any::<u64>(), x in 0u32..100_000, y in 0u32..100_000,
        width in 1u32..10_000, height in 1u32..10_000,
    ) {
        for event in [
            ClientEvent::Connect, ClientEvent::NextEvent, ClientEvent::ReadKey, ClientEvent::WaitEvent, ClientEvent::SelectPointer, ClientEvent::RegisterBuffer { buffer },
            ClientEvent::GetOutput { index: x },
            ClientEvent::Submit { frame, buffer, configure_serial: 0, damage: Damage { x, y, width, height } },
            ClientEvent::Submit { frame, buffer, configure_serial: buffer, damage: Damage { x, y, width, height } },
            ClientEvent::Submit { frame, buffer, configure_serial: buffer, damage: Damage { x: 0, y: 0, width: 0, height: 0 } },
            ClientEvent::CloseAnswer { serial: frame, decision: CloseDecision::Close },
            ClientEvent::CloseAnswer { serial: frame, decision: CloseDecision::KeepOpen },
            ClientEvent::CloseAnswer { serial: frame, decision: CloseDecision::Pending },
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
            CompositorEvent::Connected, CompositorEvent::SurfaceClosed, CompositorEvent::TitleSet, CompositorEvent::DrawNext,
            CompositorEvent::CloseRequested { serial: frame },
            CompositorEvent::Configure { width, height, serial: 0, state: WindowState::Normal },
            CompositorEvent::Configure { width, height, serial: frame, state: WindowState::Maximized },
            CompositorEvent::Configure { width, height, serial: frame, state: WindowState::Fullscreen },
            CompositorEvent::Configure { width, height, serial: frame, state: WindowState::Tiled },
            CompositorEvent::Output { index: x, output: Some(Output { id: buffer, x: -(x as i32), y: y as i32, width, height }) },
            CompositorEvent::Output { index: x, output: None },
            CompositorEvent::Hidden, CompositorEvent::Presented { frame, monotonic_ns: time },
            CompositorEvent::Discarded { frame }, CompositorEvent::Released { frame },
            CompositorEvent::Input(Key::Tab), CompositorEvent::Input(Key::ShiftTab),
            CompositorEvent::Input(Key::Enter), CompositorEvent::Input(Key::Space),
            CompositorEvent::ClientBudgetAvailable, CompositorEvent::BufferRegistered { buffer },
            CompositorEvent::PointerSelected,
            CompositorEvent::Pointer { x: -(x as i32), y: y as i32, event: PointerEvent::Motion },
            CompositorEvent::Pointer { x: x as i32, y: -(y as i32), event: PointerEvent::Press(PointerButton::Left) },
            CompositorEvent::Pointer { x: x as i32, y: y as i32, event: PointerEvent::Release(PointerButton::Right) },
            CompositorEvent::Pointer { x: x as i32, y: y as i32, event: PointerEvent::Press(PointerButton::Middle) },
            CompositorEvent::Pointer { x: x as i32, y: y as i32, event: PointerEvent::Wheel(-(width as i32)) },
            CompositorEvent::Pointer { x: 0, y: 0, event: PointerEvent::Leave },
            CompositorEvent::Rejected(Rejection::Malformed), CompositorEvent::Rejected(Rejection::Session),
            CompositorEvent::Rejected(Rejection::BufferBudget), CompositorEvent::Rejected(Rejection::UnknownBuffer),
            CompositorEvent::Rejected(Rejection::NoEvent), CompositorEvent::Rejected(Rejection::ResizeDeferred), CompositorEvent::Rejected(Rejection::PixelTransportUnavailable),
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
    fn any_unknown_opcode_is_rejected(op in prop_oneof![Just(0u32), 11u32..=12, 31u32..=u32::MAX]) {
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
fn submit_requires_a_serial_for_zero_damage_and_still_rejects_padding() {
    let message = ClientMessage {
        generation: 3,
        event: ClientEvent::Submit {
            frame: 4,
            buffer: 5,
            configure_serial: 42,
            damage: Damage {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
        },
    };
    let mut bytes = [0; MAX_ENCODED];
    let len = message.encode(&mut bytes).unwrap();
    for (offset, value) in [(40, 0), (48, 1), (52, 1), (56, 1), (64, 1)] {
        let mut damaged = bytes;
        damaged[offset] = value;
        assert_eq!(
            ClientMessage::decode(&damaged[..len]),
            Err(DecodeError::Value)
        );
    }
}

#[test]
fn pointer_events_have_one_encoding() {
    let mut bytes = [0; MAX_ENCODED];
    for event in [PointerEvent::Wheel(0), PointerEvent::Leave] {
        let message = CompositorMessage {
            generation: 1,
            event: CompositorEvent::Pointer { x: 1, y: 0, event },
        };
        assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    }
    let message = CompositorMessage {
        generation: 1,
        event: CompositorEvent::Pointer {
            x: 3,
            y: 4,
            event: PointerEvent::Motion,
        },
    };
    let len = message.encode(&mut bytes).unwrap();
    assert_eq!(&bytes[8..12], &29u32.to_le_bytes());
    // Kind word (low half of the third payload word), then the argument.
    for (offset, value) in [(32, 0), (32, 6), (36, 1)] {
        let mut damaged = bytes;
        damaged[offset] = value;
        assert_eq!(
            CompositorMessage::decode(&damaged[..len]),
            Err(DecodeError::Value)
        );
    }
    // A Press with an unknown button, and a Leave with a position.
    let mut damaged = bytes;
    damaged[32] = 2;
    damaged[36] = 3;
    assert_eq!(
        CompositorMessage::decode(&damaged[..len]),
        Err(DecodeError::Value)
    );
    let mut damaged = bytes;
    damaged[32] = 5;
    assert_eq!(
        CompositorMessage::decode(&damaged[..len]),
        Err(DecodeError::Value)
    );
}

#[test]
fn output_enumeration_requires_the_current_protocol_version() {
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
    assert_eq!(&bytes[6..8], &VERSION.to_le_bytes());
    for old in 2..VERSION {
        bytes[6..8].copy_from_slice(&old.to_le_bytes());
        assert_eq!(
            ClientMessage::decode(&bytes[..len]),
            Err(DecodeError::Version)
        );
    }
    let len = reply.encode(&mut bytes).unwrap();
    assert_eq!(&bytes[6..8], &VERSION.to_le_bytes());
    for old in 2..VERSION {
        bytes[6..8].copy_from_slice(&old.to_le_bytes());
        assert_eq!(
            CompositorMessage::decode(&bytes[..len]),
            Err(DecodeError::Version)
        );
    }
}

#[test]
fn close_wire_layout_and_validation() {
    let mut bytes = [0; MAX_ENCODED];
    let request = CompositorMessage {
        generation: 2,
        event: CompositorEvent::CloseRequested { serial: 17 },
    };
    let length = request.encode(&mut bytes).unwrap();
    assert_eq!(length, 40);
    assert_eq!(&bytes[8..12], &20u32.to_le_bytes());
    assert_eq!(&bytes[16..24], &2u64.to_le_bytes());
    assert_eq!(&bytes[24..32], &17u64.to_le_bytes());
    assert_eq!(&bytes[32..40], &[0; 8]);
    bytes[32] = 1;
    assert_eq!(
        CompositorMessage::decode(&bytes[..length]),
        Err(DecodeError::Value)
    );
    bytes[32] = 0;
    bytes[24] = 0;
    assert_eq!(
        CompositorMessage::decode(&bytes[..length]),
        Err(DecodeError::Value)
    );

    let answer = ClientMessage {
        generation: 2,
        event: ClientEvent::CloseAnswer {
            serial: 17,
            decision: CloseDecision::Pending,
        },
    };
    let length = answer.encode(&mut bytes).unwrap();
    assert_eq!(length, 40);
    assert_eq!(&bytes[8..12], &21u32.to_le_bytes());
    assert_eq!(&bytes[24..32], &17u64.to_le_bytes());
    assert_eq!(&bytes[32..36], &2u32.to_le_bytes());
    assert_eq!(&bytes[36..40], &[0; 4]);
    for (offset, invalid_byte) in [(24, 0), (32, 3), (36, 1)] {
        let mut invalid = bytes;
        invalid[offset] = invalid_byte;
        assert_eq!(
            ClientMessage::decode(&invalid[..length]),
            Err(DecodeError::Value)
        );
    }
}

#[test]
fn configure_rejects_unknown_state_and_padding() {
    let mut bytes = [0; MAX_ENCODED];
    let message = CompositorMessage {
        generation: 2,
        event: CompositorEvent::Configure {
            width: 640,
            height: 480,
            serial: 11,
            state: WindowState::Tiled,
        },
    };
    let length = message.encode(&mut bytes).unwrap();
    assert_eq!(&bytes[32..40], &11u64.to_le_bytes());
    for (offset, invalid_byte) in [(40, 4), (44, 1)] {
        let mut invalid = bytes;
        invalid[offset] = invalid_byte;
        assert_eq!(
            CompositorMessage::decode(&invalid[..length]),
            Err(DecodeError::Value)
        );
    }
}

#[test]
fn title_wire_has_one_exact_utf8_payload_and_rejects_oversize() {
    use libtoren::wire::{HEADER_SIZE, header};
    use toren_gui_proto::{MAX_TITLE_BYTES, PROTOCOL, Title, VERSION};

    let mut bytes = [0; MAX_ENCODED + 1];
    for text in ["", "سلام 👩\u{200d}💻", &"é".repeat(MAX_TITLE_BYTES / 2)] {
        let message = ClientMessage {
            generation: 17,
            event: ClientEvent::SetTitle(Title::new(text).unwrap()),
        };
        let len = message.encode(&mut bytes).unwrap();
        assert_eq!(len, HEADER_SIZE + 8 + text.len());
        assert_eq!(ClientMessage::decode(&bytes[..len]), Ok(message));
        assert_eq!(
            CompositorMessage::decode(&bytes[..len]),
            Err(DecodeError::Operation)
        );
    }
    for (count, byte) in [(1, 0xff), (MAX_TITLE_BYTES + 1, b'a')] {
        let size = header(&mut bytes, PROTOCOL, VERSION, 23, 0, 8 + count).unwrap();
        bytes[HEADER_SIZE + 8..size].fill(byte);
        assert_eq!(
            ClientMessage::decode(&bytes[..size]),
            Err(DecodeError::Value)
        );
    }
    assert!(Title::new(&"x".repeat(MAX_TITLE_BYTES + 1)).is_err());
}
