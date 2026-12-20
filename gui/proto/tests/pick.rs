// SPDX-License-Identifier: MIT OR Apache-2.0
//! File pick messages (protocol 12, ADR-0037).

use libtoren::wire::{DecodeError, HEADER_SIZE};
use proptest::prelude::*;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, MAX_ENCODED, ObjectKind,
    PickEnd, PickKind, PickName, PickRequest, Rejection,
    pick::{MAX_PICK_NAME_BYTES, valid_filter, valid_name},
};

fn roundtrip_client(request: PickRequest) -> Vec<u8> {
    let message = ClientMessage {
        generation: 7,
        event: ClientEvent::Pick(request),
    };
    let mut bytes = [0; MAX_ENCODED];
    let len = message.encode(&mut bytes).unwrap();
    assert_eq!(ClientMessage::decode(&bytes[..len]), Ok(message));
    for cut in 0..len {
        assert!(ClientMessage::decode(&bytes[..cut]).is_err(), "cut {cut}");
    }
    bytes[..len].to_vec()
}

#[test]
fn every_pick_kind_roundtrips_with_its_own_op() {
    let longest = "n".repeat(MAX_PICK_NAME_BYTES);
    let requests = [
        PickRequest::open_file(false, false),
        PickRequest::open_file(true, true)
            .with_filter("Text files", "txt md")
            .unwrap(),
        PickRequest::save_file("").unwrap(),
        PickRequest::save_file("notes.txt")
            .unwrap()
            .with_filter("Textfiler", "txt")
            .unwrap(),
        PickRequest::save_file(&longest)
            .unwrap()
            .with_filter(&"l".repeat(64), "a1 b2 c3 d4 e5 f6 g7 h8")
            .unwrap(),
        PickRequest::open_folder(false),
        PickRequest::open_folder(true),
        PickRequest::recent_files(),
    ];
    for request in requests {
        let bytes = roundtrip_client(request);
        assert_eq!(
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            request.kind as u32
        );
    }
}

#[test]
fn combinations_the_constructors_never_build_are_rejected() {
    let base = PickRequest::open_file(false, false);
    let name = PickName::new("a.txt").unwrap();
    let bad = [
        // An open names no file; a folder or recent pick takes no filter.
        PickRequest { name, ..base },
        PickRequest {
            kind: PickKind::OpenFolder,
            multiple: true,
            ..base
        },
        PickRequest {
            kind: PickKind::RecentFiles,
            write: true,
            ..base
        },
        PickRequest {
            kind: PickKind::OpenFolder,
            ..base.with_filter("Text", "txt").unwrap()
        },
        // A save is always read-write and single.
        PickRequest {
            kind: PickKind::SaveFile,
            ..base
        },
        PickRequest {
            kind: PickKind::SaveFile,
            write: true,
            multiple: true,
            ..base
        },
    ];
    let mut bytes = [0; MAX_ENCODED];
    for request in bad {
        assert!(!request.valid(), "{request:?}");
        let message = ClientMessage {
            generation: 1,
            event: ClientEvent::Pick(request),
        };
        assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    }
    // A label needs extensions and the other way round; names stay names.
    assert!(base.with_filter("Text", "").is_err());
    assert!(base.with_filter("", "txt").is_err());
    assert!(base.with_filter("Te\nxt", "txt").is_err());
    for name in [".", "..", "a/b", "a\0b"] {
        assert!(PickRequest::save_file(name).is_err(), "{name:?}");
    }
    assert!(PickRequest::save_file(&"n".repeat(MAX_PICK_NAME_BYTES + 1)).is_err());
}

#[test]
fn decoded_flags_lengths_and_texts_are_checked() {
    let request = PickRequest::save_file("a.txt")
        .unwrap()
        .with_filter("Text", "txt")
        .unwrap();
    let good = roundtrip_client(request);
    let flags = HEADER_SIZE + 8;
    let lengths = HEADER_SIZE + 16;
    let mut bytes = good.clone();
    bytes[flags] = 0b101; // unknown flag
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
    let mut bytes = good.clone();
    bytes[flags] = 0; // a read-only save
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
    let mut bytes = good.clone();
    bytes[lengths + 6] = 1; // a fourth length
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
    let mut bytes = good.clone();
    bytes[lengths] = 4; // name "a.tx", label "tTex", filter "t" + one byte left
    assert!(ClientMessage::decode(&bytes).is_err());
    let mut bytes = good.clone();
    let text = HEADER_SIZE + 24;
    bytes[text + 1] = b'/'; // "a/txt"
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
    let mut bytes = good;
    let filter = bytes.len() - 3;
    bytes[filter] = b'T'; // upper case extension
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
}

#[test]
fn pick_events_roundtrip() {
    let name = PickName::new(&"å".repeat(MAX_PICK_NAME_BYTES / 2)).unwrap();
    let events = [
        CompositorEvent::PickStarted { serial: 3 },
        CompositorEvent::FileChosen {
            serial: 3,
            kind: ObjectKind::File,
            name: PickName::new("notes.txt").unwrap(),
        },
        CompositorEvent::FileChosen {
            serial: u64::MAX,
            kind: ObjectKind::Folder,
            name,
        },
        CompositorEvent::PickEnded {
            serial: 3,
            reason: PickEnd::Done,
        },
        CompositorEvent::PickEnded {
            serial: 3,
            reason: PickEnd::Unavailable,
        },
        CompositorEvent::Rejected(Rejection::PickerBusy),
        CompositorEvent::Rejected(Rejection::Unavailable),
    ];
    let mut bytes = [0; MAX_ENCODED];
    for event in events {
        let message = CompositorMessage {
            generation: 9,
            event,
        };
        let len = message.encode(&mut bytes).unwrap();
        assert_eq!(CompositorMessage::decode(&bytes[..len]), Ok(message));
        for cut in 0..len {
            assert!(CompositorMessage::decode(&bytes[..cut]).is_err());
        }
    }
}

#[test]
fn invalid_pick_events_are_rejected() {
    let mut bytes = [0; MAX_ENCODED];
    for event in [
        CompositorEvent::PickStarted { serial: 0 },
        CompositorEvent::PickEnded {
            serial: 0,
            reason: PickEnd::Done,
        },
        CompositorEvent::FileChosen {
            serial: 1,
            kind: ObjectKind::File,
            name: PickName::new("..").unwrap(),
        },
        CompositorEvent::FileChosen {
            serial: 1,
            kind: ObjectKind::File,
            name: PickName::EMPTY,
        },
    ] {
        let message = CompositorMessage {
            generation: 1,
            event,
        };
        assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    }
    let chosen = CompositorMessage {
        generation: 1,
        event: CompositorEvent::FileChosen {
            serial: 1,
            kind: ObjectKind::Folder,
            name: PickName::new("Docs").unwrap(),
        },
    };
    let len = chosen.encode(&mut bytes).unwrap();
    let shape = HEADER_SIZE + 16;
    let mut bad = bytes[..len].to_vec();
    bad[shape] = 2; // unknown kind
    assert_eq!(CompositorMessage::decode(&bad), Err(DecodeError::Value));
    let mut bad = bytes[..len].to_vec();
    bad[shape + 4] = 3; // length disagrees with the text
    assert_eq!(CompositorMessage::decode(&bad), Err(DecodeError::Length));
    let ended = CompositorMessage {
        generation: 1,
        event: CompositorEvent::PickEnded {
            serial: 1,
            reason: PickEnd::Cancelled,
        },
    };
    let len = ended.encode(&mut bytes).unwrap();
    bytes[len - 8] = 4;
    assert_eq!(
        CompositorMessage::decode(&bytes[..len]),
        Err(DecodeError::Value)
    );
}

proptest! {
    #[test]
    fn names_and_filters_follow_the_rules(name in ".{0,80}", filter in "[a-z0-9 A-Z.]{0,40}") {
        let request = PickRequest::save_file(&name);
        prop_assert_eq!(request.is_ok(), name.is_empty() || valid_name(&name));
        let filtered = PickRequest::open_file(false, false).with_filter("Files", &filter);
        prop_assert_eq!(filtered.is_ok(), !filter.is_empty() && valid_filter(&filter));
        if let Ok(request) = filtered {
            roundtrip_client(request);
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_decoders(op in 35u32..=41, payload in proptest::collection::vec(any::<u8>(), 0..400)) {
        let mut bytes = vec![0; HEADER_SIZE + payload.len()];
        libtoren::wire::header(&mut bytes, toren_gui_proto::PROTOCOL, toren_gui_proto::VERSION, op, 0, payload.len()).unwrap();
        bytes[HEADER_SIZE..].copy_from_slice(&payload);
        if let Ok(message) = ClientMessage::decode(&bytes) {
            let mut out = [0; MAX_ENCODED];
            let len = message.encode(&mut out).unwrap();
            prop_assert_eq!(&out[..len], &bytes[..]);
        }
        if let Ok(message) = CompositorMessage::decode(&bytes) {
            let mut out = [0; MAX_ENCODED];
            let len = message.encode(&mut out).unwrap();
            prop_assert_eq!(&out[..len], &bytes[..]);
        }
    }
}
