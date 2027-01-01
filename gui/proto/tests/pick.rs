// SPDX-License-Identifier: MIT OR Apache-2.0
//! File pick messages (protocol 12, ADR-0037).

use libtoren::wire::{DecodeError, HEADER_SIZE};
use proptest::prelude::*;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, MAX_ENCODED, ObjectKind,
    PickEnd, PickKind, PickRequest, PickTexts, Rejection,
    pick::{MAX_PICK_NAME_BYTES, chosen_name, valid_filter, valid_name},
};

fn texts<'a>(name: &'a str, label: &'a str, filter: &'a str) -> PickTexts<'a> {
    PickTexts {
        name,
        label,
        filter,
    }
}

fn roundtrip_client(request: PickRequest, texts: &PickTexts<'_>) -> Vec<u8> {
    let mut bytes = [0; MAX_ENCODED];
    let len = ClientMessage::encode_pick(&mut bytes, 7, request, texts).unwrap();
    assert_eq!(
        ClientMessage::decode(&bytes[..len]),
        Ok(ClientMessage {
            generation: 7,
            event: ClientEvent::Pick(request),
        })
    );
    assert_eq!(PickTexts::of(&bytes[..len]).as_ref(), Some(texts));
    for cut in 0..len {
        assert!(ClientMessage::decode(&bytes[..cut]).is_err(), "cut {cut}");
        assert_eq!(PickTexts::of(&bytes[..cut]), None);
    }
    bytes[..len].to_vec()
}

#[test]
fn every_pick_kind_roundtrips_with_its_own_op() {
    let longest = "n".repeat(MAX_PICK_NAME_BYTES);
    let label = "l".repeat(64);
    let path = format!("{longest}/{}", "p".repeat(63));
    let cases = [
        (PickRequest::open_file(false, false), PickTexts::NONE),
        (
            PickRequest::open_file(true, true),
            texts("", "Text files", "txt md"),
        ),
        (PickRequest::save_file(), PickTexts::NONE),
        (
            PickRequest::save_file(),
            texts("notes.txt", "Textfiler", "txt"),
        ),
        (
            PickRequest::save_file(),
            texts(&longest, &label, "a1 b2 c3 d4 e5 f6 g7 h8"),
        ),
        (PickRequest::open_folder(false), PickTexts::NONE),
        (PickRequest::open_folder(true), PickTexts::NONE),
        (PickRequest::recent_files(), PickTexts::NONE),
        (PickRequest::show_rights(), PickTexts::NONE),
        (PickRequest::choose_program(), PickTexts::NONE),
        (PickRequest::clip(false), PickTexts::NONE),
        (PickRequest::clip(false), texts("Desktop/a b.txt", "", "")),
        (PickRequest::clip(true), texts("/system/b/", "", "")),
        (
            PickRequest::start_program(),
            texts("windows.a/Start/My game", "", ""),
        ),
        (PickRequest::app_data(), PickTexts::NONE),
        (PickRequest::open_in_app(), texts("Photos/a.png", "", "")),
        (PickRequest::open_in_app(), texts(&path, "files", "")),
        (
            PickRequest::open_in_app(),
            texts("/system/assets/a.png", "", ""),
        ),
        (PickRequest::start_file(), texts(&path, "", "")),
        (PickRequest::open_with(), texts(&path, "", "")),
        (PickRequest::system(), PickTexts::NONE),
        (PickRequest::home(), PickTexts::NONE),
        (PickRequest::home(), texts("documents", "", "")),
        (PickRequest::home(), texts("home:Desktop/a", "", "")),
        (PickRequest::show_folder(), texts("Firefox", "", "")),
        (PickRequest::show_folder(), texts("Desktop/a", "", "")),
    ];
    for (request, texts) in cases {
        let bytes = roundtrip_client(request, &texts);
        assert_eq!(
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            request.kind as u32
        );
        assert!(bytes.len() <= MAX_ENCODED);
    }
    // `encode` writes a pick without texts.
    let message = ClientMessage {
        generation: 1,
        event: ClientEvent::Pick(PickRequest::recent_files()),
    };
    let mut bytes = [0; MAX_ENCODED];
    let len = message.encode(&mut bytes).unwrap();
    assert_eq!(ClientMessage::decode(&bytes[..len]), Ok(message));
}

#[test]
fn combinations_the_constructors_never_build_are_rejected() {
    let open = PickRequest::open_file(false, false);
    let long_label = "l".repeat(65);
    let bad = [
        // An open names no file; a folder or recent pick takes no texts.
        (open, texts("a.txt", "", "")),
        (
            PickRequest {
                multiple: true,
                ..PickRequest::open_folder(false)
            },
            PickTexts::NONE,
        ),
        (
            PickRequest {
                write: true,
                ..PickRequest::recent_files()
            },
            PickTexts::NONE,
        ),
        // The app's data folder is always read-write and takes no texts.
        (
            PickRequest {
                write: false,
                ..PickRequest::app_data()
            },
            PickTexts::NONE,
        ),
        (PickRequest::app_data(), texts("score", "", "")),
        // So is the home.
        (
            PickRequest {
                write: false,
                ..PickRequest::home()
            },
            PickTexts::NONE,
        ),
        (PickRequest::home(), texts("a//b", "", "")),
        (PickRequest::home(), texts("home/../b", "", "")),
        (PickRequest::choose_program(), texts("a", "", "")),
        (PickRequest::clip(true), PickTexts::NONE),
        (PickRequest::clip(false), texts("a/../b", "", "")),
        (PickRequest::start_program(), texts("", "", "")),
        (PickRequest::start_program(), texts("a\nb", "", "")),
        (PickRequest::show_folder(), texts("/a", "", "")),
        (PickRequest::show_folder(), texts("a/..", "", "")),
        (PickRequest::show_folder(), texts("", "", "")),
        // The system is only looked at.
        (
            PickRequest {
                write: true,
                ..PickRequest::system()
            },
            PickTexts::NONE,
        ),
        (PickRequest::system(), texts("linux", "", "")),
        (PickRequest::home(), texts("", "Text", "txt")),
        (PickRequest::open_folder(false), texts("", "Text", "txt")),
        // A save is always read-write and single.
        (
            PickRequest {
                write: false,
                ..PickRequest::save_file()
            },
            PickTexts::NONE,
        ),
        (
            PickRequest {
                multiple: true,
                ..PickRequest::save_file()
            },
            PickTexts::NONE,
        ),
        // A label needs extensions and the other way round.
        (open, texts("", "Text", "")),
        (open, texts("", "", "txt")),
        (open, texts("", "Te\nxt", "txt")),
        (open, texts("", &long_label, "txt")),
        (open, texts("", "Text", "TXT")),
        (open, texts("", "Text", "a b c d e f g h i")),
    ];
    let mut bytes = [0; MAX_ENCODED];
    for (request, texts) in bad {
        assert!(!request.valid(&texts), "{request:?} {texts:?}");
        assert_eq!(
            ClientMessage::encode_pick(&mut bytes, 1, request, &texts),
            Err(DecodeError::Value)
        );
    }
    let longest = "n".repeat(MAX_PICK_NAME_BYTES + 1);
    for name in [".", "..", "a/b", "a\0b", &longest] {
        assert!(
            !PickRequest::save_file().valid(&texts(name, "", "")),
            "{name:?}"
        );
    }
}

#[test]
fn decoded_flags_lengths_and_texts_are_checked() {
    let good = roundtrip_client(PickRequest::save_file(), &texts("a.txt", "Text", "txt"));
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
    bytes[lengths] = 4; // the lengths no longer cover the texts
    assert!(ClientMessage::decode(&bytes).is_err());
    let mut bytes = good.clone();
    let text = HEADER_SIZE + 24;
    bytes[text + 1] = b'/'; // "a/txt"
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
    assert_eq!(PickTexts::of(&bytes), None);
    let mut bytes = good;
    let filter = bytes.len() - 3;
    bytes[filter] = b'T'; // upper case extension
    assert_eq!(ClientMessage::decode(&bytes), Err(DecodeError::Value));
}

#[test]
fn pick_events_roundtrip() {
    let events = [
        CompositorEvent::PickStarted { serial: 3 },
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
    let long = "å".repeat(MAX_PICK_NAME_BYTES / 2);
    for (serial, kind, name) in [
        (3, ObjectKind::File, "notes.txt"),
        (u64::MAX, ObjectKind::Folder, long.as_str()),
        (4, ObjectKind::Shortcut, "Mines"),
        (5, ObjectKind::Clip, "clip"),
    ] {
        let message = CompositorMessage {
            generation: 9,
            event: CompositorEvent::FileChosen { serial, kind },
        };
        // The name is not part of the event: `encode` cannot write it.
        assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
        let len = message.encode_chosen(&mut bytes, name).unwrap();
        assert_eq!(CompositorMessage::decode(&bytes[..len]), Ok(message));
        assert_eq!(chosen_name(&bytes[..len]), Some(name));
        for cut in 0..len {
            assert!(CompositorMessage::decode(&bytes[..cut]).is_err());
            assert_eq!(chosen_name(&bytes[..cut]), None);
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
    ] {
        let message = CompositorMessage {
            generation: 1,
            event,
        };
        assert_eq!(message.encode(&mut bytes), Err(DecodeError::Value));
    }
    let chosen = |serial| CompositorMessage {
        generation: 1,
        event: CompositorEvent::FileChosen {
            serial,
            kind: ObjectKind::Folder,
        },
    };
    for (serial, name) in [(1, ".."), (1, ""), (1, "a//b"), (1, "a/.."), (0, "a")] {
        assert_eq!(
            chosen(serial).encode_chosen(&mut bytes, name),
            Err(DecodeError::Value)
        );
    }
    // Only a folder can have a path.
    let file = CompositorMessage {
        generation: 1,
        event: CompositorEvent::FileChosen {
            serial: 1,
            kind: ObjectKind::File,
        },
    };
    assert_eq!(
        file.encode_chosen(&mut bytes, "a/b"),
        Err(DecodeError::Value)
    );
    assert!(chosen(1).encode_chosen(&mut bytes, "a/b").is_ok());
    // Only FileChosen has a name.
    let started = CompositorMessage {
        generation: 1,
        event: CompositorEvent::PickStarted { serial: 1 },
    };
    assert_eq!(
        started.encode_chosen(&mut bytes, "a"),
        Err(DecodeError::Value)
    );
    let len = chosen(1).encode_chosen(&mut bytes, "Docs").unwrap();
    let shape = HEADER_SIZE + 16;
    let mut bad = bytes[..len].to_vec();
    bad[shape] = 4; // unknown kind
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

#[test]
fn protocol_events_stay_small() {
    // They are copied through the compositor's call chain on a 16 KiB
    // stack; texts stay in the message buffer.
    assert!(
        size_of::<ClientEvent>() <= 144,
        "{}",
        size_of::<ClientEvent>()
    );
    assert!(
        size_of::<CompositorEvent>() <= 40,
        "{}",
        size_of::<CompositorEvent>()
    );
}

proptest! {
    #[test]
    fn names_and_filters_follow_the_rules(name in ".{0,80}", filter in "[a-z0-9 A-Z.]{0,40}") {
        let save = PickRequest::save_file();
        let named = texts(&name, "", "");
        prop_assert_eq!(save.valid(&named), name.is_empty() || valid_name(&name));
        let filtered = texts("", "Files", &filter);
        let open = PickRequest::open_file(false, false);
        prop_assert_eq!(open.valid(&filtered), !filter.is_empty() && valid_filter(&filter));
        if open.valid(&filtered) {
            roundtrip_client(open, &filtered);
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_decoders(op in 35u32..=41, payload in proptest::collection::vec(any::<u8>(), 0..400)) {
        let mut bytes = vec![0; HEADER_SIZE + payload.len()];
        libtoren::wire::header(&mut bytes, toren_gui_proto::PROTOCOL, toren_gui_proto::VERSION, op, 0, payload.len()).unwrap();
        bytes[HEADER_SIZE..].copy_from_slice(&payload);
        let mut out = [0; MAX_ENCODED];
        if let Ok(ClientMessage { generation, event: ClientEvent::Pick(request) }) = ClientMessage::decode(&bytes) {
            let texts = PickTexts::of(&bytes).unwrap();
            let len = ClientMessage::encode_pick(&mut out, generation, request, &texts).unwrap();
            prop_assert_eq!(&out[..len], &bytes[..]);
        } else {
            prop_assert_eq!(PickTexts::of(&bytes), None);
        }
        if let Ok(message) = CompositorMessage::decode(&bytes) {
            let len = match chosen_name(&bytes) {
                Some(name) => message.encode_chosen(&mut out, name).unwrap(),
                None => message.encode(&mut out).unwrap(),
            };
            prop_assert_eq!(&out[..len], &bytes[..]);
        }
    }
}

#[test]
fn pick_kinds_match_their_ops() {
    for (kind, op) in [
        (PickKind::OpenFile, 35),
        (PickKind::SaveFile, 36),
        (PickKind::OpenFolder, 37),
        (PickKind::RecentFiles, 38),
    ] {
        assert_eq!(kind as u32, op);
        assert_eq!(kind.shows_dialog(), op != 38);
    }
}

#[test]
fn a_file_for_another_app_is_a_plain_path() {
    let open = PickRequest::open_in_app();
    let long = "n/".repeat(160);
    for path in [
        "", "/", "//a", "/a/", "/../a", "a/", "a//b", "..", "a/../b", "./a", "a\0b", &long,
    ] {
        assert!(!open.valid(&texts(path, "", "")), "{path:?}");
    }
    assert!(!open.valid(&texts("a.png", "", "png")));
    assert!(
        !PickRequest {
            write: true,
            ..open
        }
        .valid(&texts("a.png", "", ""))
    );
    // No dialog, but still only in answer to the user.
    assert!(!open.kind.shows_dialog() && open.kind.needs_input());
    let with = PickRequest::open_with();
    assert!(!with.kind.shows_dialog() && with.kind.needs_input());
    // A program from a file asks first.
    let start = PickRequest::start_file();
    assert!(!start.valid(&PickTexts::NONE) && start.kind.shows_dialog());
    assert!(!PickKind::Home.needs_input() && !PickKind::System.needs_input());
}
