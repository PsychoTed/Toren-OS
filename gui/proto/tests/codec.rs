// SPDX-License-Identifier: MIT OR Apache-2.0

use libtoren::wire::DecodeError;
use proptest::prelude::*;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CloseDecision, CompositorEvent, CompositorMessage, Damage, Key,
    LogicalSize, MAX_ENCODED, MAX_LOGICAL_SIDE, Output, Page, PointerButton, PointerEvent,
    PointerShape, Rejection, SizeSpec, VERSION, WindowAction, WindowState,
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

#[test]
fn a_page_has_one_name_and_one_encoding() {
    for bad in ["Appearance", "a b", "a/b", "seventeen-letters", "å"] {
        assert_eq!(Page::new(bad), None, "{bad}");
    }
    let page = Page::new("logs").unwrap();
    assert_eq!(page.as_str(), "logs");
    let mut bytes = [0; MAX_ENCODED];
    let event = CompositorEvent::Page(page);
    let size = CompositorMessage {
        generation: 1,
        event,
    }
    .encode(&mut bytes)
    .unwrap();
    // A letter after the end of the name.
    bytes[size - 1] = b'x';
    assert_eq!(
        CompositorMessage::decode(&bytes[..size]),
        Err(DecodeError::Value)
    );
}

#[test]
fn a_minimized_window_is_never_focused() {
    let mut bytes = [0; MAX_ENCODED];
    let message = CompositorMessage {
        generation: 1,
        event: CompositorEvent::Activity {
            focused: true,
            minimized: true,
        },
    };
    assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    // The same words, built by hand, do not decode either.
    let size = CompositorMessage {
        generation: 1,
        event: CompositorEvent::Activity {
            focused: true,
            minimized: false,
        },
    }
    .encode(&mut bytes)
    .unwrap();
    bytes[size - 8] = 1;
    assert_eq!(
        CompositorMessage::decode(&bytes[..size]),
        Err(DecodeError::Value)
    );
    bytes[size - 8] = 2;
    bytes[size - 16] = 0;
    assert_eq!(
        CompositorMessage::decode(&bytes[..size]),
        Err(DecodeError::Value)
    );
}

proptest! {
    #[test]
    fn all_operations_roundtrip_and_reject_every_truncation(
        generation in any::<u64>(), frame in 1u64..=u64::MAX, buffer in 1u64..=u64::MAX,
        time in any::<u64>(), x in 0u32..100_000, y in 0u32..100_000,
        width in 1u32..10_000, height in 1u32..10_000,
    ) {
        for event in [
            ClientEvent::Connect, ClientEvent::NextEvent, ClientEvent::ReadKey, ClientEvent::WaitEvent, ClientEvent::SelectPointer, ClientEvent::SelectActivity, ClientEvent::AskPage, ClientEvent::AskScreen, ClientEvent::SelectWake { bits: buffer }, ClientEvent::RegisterBuffer { buffer },
            ClientEvent::GetOutput { index: x },
            ClientEvent::RequestSize(SizeSpec::DEFAULT),
            ClientEvent::RequestSize(SizeSpec {
                default: LogicalSize { width, height },
                min: LogicalSize { width: 1, height },
                max: LogicalSize { width: 0, height: height + 1 },
                uses_escape: true,
                own_title: true,
            }),
            ClientEvent::RequestState(WindowState::Normal),
            ClientEvent::RequestState(WindowState::Maximized),
            ClientEvent::RequestState(WindowState::Fullscreen),
            ClientEvent::RequestAction(WindowAction::Move),
            ClientEvent::RequestAction(WindowAction::Minimize),
            ClientEvent::SetPointer(PointerShape::Text),
            ClientEvent::SetPointer(PointerShape::Rising),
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
            CompositorEvent::Configure { width, height, serial: 0, state: WindowState::Normal, scale: 100 },
            CompositorEvent::Configure { width, height, serial: frame, state: WindowState::Maximized, scale: 100 },
            CompositorEvent::Configure { width, height, serial: frame, state: WindowState::Fullscreen, scale: 100 },
            CompositorEvent::Configure { width, height, serial: frame, state: WindowState::Tiled, scale: 125 },
            CompositorEvent::Output { index: x, output: Some(Output { id: buffer, x: -(x as i32), y: y as i32, width, height }) },
            CompositorEvent::Output { index: x, output: None },
            CompositorEvent::Hidden, CompositorEvent::Presented { frame, monotonic_ns: time },
            CompositorEvent::Discarded { frame }, CompositorEvent::Released { frame },
            CompositorEvent::Input(Key::Tab), CompositorEvent::Input(Key::ShiftTab),
            CompositorEvent::Input(Key::Enter), CompositorEvent::Input(Key::Space),
            CompositorEvent::ClientBudgetAvailable, CompositorEvent::BufferRegistered { buffer },
            CompositorEvent::PointerSelected, CompositorEvent::WakeSelected, CompositorEvent::SizeRequested, CompositorEvent::StateRequested,
            CompositorEvent::Activity { focused: true, minimized: false },
            CompositorEvent::Activity { focused: false, minimized: false },
            CompositorEvent::Activity { focused: false, minimized: true },
            CompositorEvent::Screen { width: 3840, height: 2160 }, CompositorEvent::Page(Page::default()), CompositorEvent::Page(Page::new("localisation").unwrap()),
            CompositorEvent::Page(Page::new("sixteen-letters-").unwrap()),
            CompositorEvent::Rejected(Rejection::NotAllowed),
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
    fn any_unknown_opcode_is_rejected(op in prop_oneof![Just(0u32), 11u32..=12, 51u32..=u32::MAX]) {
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
            scale: 100,
        },
    };
    let length = message.encode(&mut bytes).unwrap();
    assert_eq!(&bytes[32..40], &11u64.to_le_bytes());
    for (offset, invalid_byte) in [(40, 5), (44, 1)] {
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

#[test]
fn size_requests_must_be_ordered_bounded_and_have_one_encoding() {
    let size = |width, height| LogicalSize { width, height };
    let spec = |default, min, max| SizeSpec {
        default,
        min,
        max,
        uses_escape: false,
        own_title: false,
    };
    let mut bytes = [0; MAX_ENCODED];
    for bad in [
        spec(size(0, 400), size(1, 1), size(0, 0)),
        spec(size(600, 400), size(0, 1), size(0, 0)),
        spec(size(600, 400), size(601, 1), size(0, 0)),
        spec(size(600, 400), size(1, 1), size(599, 0)),
        spec(size(600, 400), size(1, 1), size(0, MAX_LOGICAL_SIDE + 1)),
        spec(size(MAX_LOGICAL_SIDE + 1, 400), size(1, 1), size(0, 0)),
    ] {
        let message = ClientMessage {
            generation: 1,
            event: ClientEvent::RequestSize(bad),
        };
        assert_eq!(
            message.encode(&mut bytes),
            Err(DecodeError::Value),
            "{bad:?}"
        );
    }

    let message = ClientMessage {
        generation: 1,
        event: ClientEvent::RequestSize(SizeSpec::DEFAULT),
    };
    let length = message.encode(&mut bytes).unwrap();
    // Payload words: generation, default, min, max, flags.
    assert_eq!(&bytes[24..32], &(600u64 | 400 << 32).to_le_bytes());
    for (offset, invalid_byte) in [(48, 4), (48, 7), (55, 1), (32, 0), (40, 1)] {
        let mut invalid = bytes;
        invalid[offset] = invalid_byte;
        assert_eq!(
            ClientMessage::decode(&invalid[..length]),
            Err(DecodeError::Value)
        );
    }
}

#[test]
fn an_app_cannot_request_the_tiled_state() {
    let mut bytes = [0; MAX_ENCODED];
    let message = ClientMessage {
        generation: 1,
        event: ClientEvent::RequestState(WindowState::Tiled),
    };
    assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    let length = ClientMessage {
        generation: 1,
        event: ClientEvent::RequestState(WindowState::Normal),
    }
    .encode(&mut bytes)
    .unwrap();
    for state in [3u8, 4] {
        bytes[length - 8] = state;
        assert_eq!(
            ClientMessage::decode(&bytes[..length]),
            Err(DecodeError::Value)
        );
    }
}

#[test]
fn clamp_keeps_a_size_within_the_spec() {
    let spec = SizeSpec {
        default: LogicalSize {
            width: 300,
            height: 400,
        },
        min: LogicalSize {
            width: 200,
            height: 300,
        },
        max: LogicalSize {
            width: 500,
            height: 0,
        },
        uses_escape: false,
        own_title: false,
    };
    assert!(spec.valid());
    assert_eq!(
        spec.clamp(LogicalSize {
            width: 100,
            height: 9000
        }),
        LogicalSize {
            width: 200,
            height: 9000
        }
    );
    assert_eq!(
        spec.clamp(LogicalSize {
            width: 800,
            height: 10
        }),
        LogicalSize {
            width: 500,
            height: 300
        }
    );
}
