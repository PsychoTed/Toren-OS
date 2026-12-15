//! Unit tests for the close and resize flows and title sanitization.

use toren_gui_api_proto::{
    Client, ClientEvent, ClientMessage, CloseDecision, Compositor, PendingClose, Rect,
    Serial, WindowId, WindowState, sanitize_title, toolkit_set_title, MAX_TITLE_BYTES,
};
use toren_gui_proto::Rejection;

fn rect(w: u32, h: u32) -> Rect {
    Rect { x: 0, y: 0, width: w, height: h }
}

fn only_serial(event: &ClientEvent) -> Serial {
    match event {
        ClientEvent::CloseRequested { serial } => *serial,
        other => panic!("expected CloseRequested, got {other:?}"),
    }
}

#[test]
fn close_decision_close_tears_down_and_notifies() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    comp.request_close(id);
    let mut client = Client::new();
    client.sync(&mut comp);
    let serial = only_serial(&client.events()[0]);

    comp.send(
        id,
        ClientMessage::AnswerClose { serial, decision: CloseDecision::Close },
    );
    comp.pump();
    client.sync(&mut comp);

    assert_eq!(client.events(), &[ClientEvent::SurfaceClosed]);
    assert!(!comp.window(id).unwrap().alive);
}

#[test]
fn keepopen_stops_the_close_handling() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    comp.request_close(id);
    let mut client = Client::new();
    client.sync(&mut comp);
    let serial = only_serial(&client.events()[0]);

    comp.send(
        id,
        ClientMessage::AnswerClose { serial, decision: CloseDecision::KeepOpen },
    );
    comp.pump();
    client.sync(&mut comp);

    // No teardown, no rejection: the window lives and is not prompting.
    assert!(client.events().is_empty());
    assert!(comp.window(id).unwrap().alive);
    assert!(!comp.not_responding_prompt(id));
    assert_eq!(comp.window(id).unwrap().pending_close, None);

    // A later close request starts fresh with a new serial.
    comp.request_close(id);
    client.sync(&mut comp);
    let second = only_serial(&client.events()[0]);
    assert_ne!(second, serial);
}

#[test]
fn pending_then_second_close_goes_straight_to_the_prompt() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    comp.request_close(id);
    let mut client = Client::new();
    client.sync(&mut comp);
    let serial = only_serial(&client.events()[0]);

    comp.send(
        id,
        ClientMessage::AnswerClose { serial, decision: CloseDecision::Pending },
    );
    comp.pump();

    // Pending stops the handling once, but shows no prompt yet.
    assert!(!comp.not_responding_prompt(id));
    assert!(comp.window(id).unwrap().alive);

    // GUI-047: the second user close goes straight to the prompt. No
    // second CloseRequested is sent, and the app is not asked again.
    comp.request_close(id);
    client.sync(&mut comp);
    assert!(client.events().is_empty());
    assert!(comp.not_responding_prompt(id));

    // GUI-044: the surface is destroyed only after the user confirms.
    comp.confirm_not_responding(id);
    client.sync(&mut comp);
    assert_eq!(client.events(), &[ClientEvent::SurfaceClosed]);
    assert!(!comp.window(id).unwrap().alive);
}

#[test]
fn confirm_without_prompt_does_nothing() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    comp.confirm_not_responding(id);
    let mut client = Client::new();
    client.sync(&mut comp);
    assert!(client.events().is_empty());
    assert!(comp.window(id).unwrap().alive);
}

#[test]
fn stale_close_serial_is_ignored_not_rejected() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    comp.request_close(id);
    let mut client = Client::new();
    client.sync(&mut comp);
    let serial = only_serial(&client.events()[0]);

    // A stale answer (wrong serial) is ignored: the window stays pending
    // and no rejection is emitted.
    comp.send(
        id,
        ClientMessage::AnswerClose {
            serial: Serial(serial.0 + 99),
            decision: CloseDecision::KeepOpen,
        },
    );
    comp.pump();
    client.sync(&mut comp);
    assert!(client.events().is_empty());
    assert_eq!(
        comp.window(id).unwrap().pending_close,
        Some(PendingClose::Awaiting(serial))
    );

    // The correct answer still works afterwards.
    comp.send(id, ClientMessage::AnswerClose { serial, decision: CloseDecision::Close });
    comp.pump();
    client.sync(&mut comp);
    assert_eq!(client.events(), &[ClientEvent::SurfaceClosed]);
}

#[test]
fn resize_ack_requires_the_matching_serial() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    let serial = comp
        .send_configure(id, 800, 600, WindowState::Normal)
        .expect("window");

    // A submit carrying a stale serial does not ack.
    comp.send(
        id,
        ClientMessage::Submit {
            frame: 1,
            buffer: 1,
            damage: Some(rect(800, 600)),
            configure_serial: Some(Serial(serial.0 + 1)),
        },
    );
    comp.pump();
    assert_eq!(comp.pending_configure(id), Some(serial));
    assert_eq!(comp.window(id).unwrap().width, 640);

    // The submit with the matching serial acks and applies the geometry.
    comp.send(
        id,
        ClientMessage::Submit {
            frame: 2,
            buffer: 1,
            damage: Some(rect(800, 600)),
            configure_serial: Some(serial),
        },
    );
    comp.pump();
    assert_eq!(comp.pending_configure(id), None);
    let window = comp.window(id).unwrap();
    assert_eq!((window.width, window.height), (800, 600));
}

#[test]
fn zero_damage_acks_a_state_only_configure() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);
    // State-only configure: same size, new state.
    let serial = comp
        .send_configure(id, 640, 480, WindowState::Maximized)
        .expect("window");

    // Zero damage with the matching serial acks and applies the state.
    comp.send(
        id,
        ClientMessage::Submit {
            frame: 1,
            buffer: 1,
            damage: None,
            configure_serial: Some(serial),
        },
    );
    comp.pump();
    assert_eq!(comp.pending_configure(id), None);
    assert_eq!(comp.window(id).unwrap().state, WindowState::Maximized);

    // Zero damage without an ack is rejected (today's codec requires
    // non-zero damage).
    comp.send(
        id,
        ClientMessage::Submit { frame: 2, buffer: 1, damage: None, configure_serial: None },
    );
    comp.pump();
    let mut client = Client::new();
    client.sync(&mut comp);
    assert_eq!(client.events(), &[ClientEvent::Rejected(Rejection::Malformed)]);

    // Zero damage for a size-changing configure is rejected: the app
    // must draw a frame at the new size.
    client.clear();
    let serial2 = comp
        .send_configure(id, 1024, 768, WindowState::Normal)
        .expect("window");
    comp.send(
        id,
        ClientMessage::Submit {
            frame: 3,
            buffer: 1,
            damage: None,
            configure_serial: Some(serial2),
        },
    );
    comp.pump();
    client.sync(&mut comp);
    assert_eq!(client.events(), &[ClientEvent::Rejected(Rejection::Malformed)]);
    assert_eq!(comp.pending_configure(id), Some(serial2));
}

#[test]
fn title_sanitization_drops_control_bidi_and_separators() {
    // Cc: NUL and ESC.
    assert_eq!(sanitize_title("a\u{0}b\u{1B}c"), "abc");
    // Bidi_Control: RLO and FSI.
    assert_eq!(sanitize_title("\u{202E}hi\u{2066}x"), "hix");
    // Zl and Zp.
    assert_eq!(sanitize_title("a\u{2028}b\u{2029}c"), "abc");
}

#[test]
fn title_sanitization_keeps_zwj_zwnj_and_other_cf() {
    // ZWJ and ZWNJ are Cf and must survive (emoji and Indic scripts).
    assert_eq!(sanitize_title("a\u{200D}b\u{200C}c"), "a\u{200D}b\u{200C}c");
    // LRM is Cf too.
    assert_eq!(sanitize_title("a\u{200E}b"), "a\u{200E}b");
    // A full ZWJ emoji sequence survives intact.
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    assert_eq!(sanitize_title(family), family);
}

#[test]
fn compositor_rejects_oversized_titles_and_stores_sanitized_ones() {
    let mut comp = Compositor::new();
    let id = WindowId(1);
    comp.open_window(id, 640, 480);

    // Over 128 bytes: rejected, title unchanged.
    comp.send(id, ClientMessage::SetTitle { title: "a".repeat(MAX_TITLE_BYTES + 1) });
    comp.pump();
    let mut client = Client::new();
    client.sync(&mut comp);
    assert_eq!(client.events(), &[ClientEvent::Rejected(Rejection::Malformed)]);
    assert!(comp.window(id).unwrap().title.is_empty());

    // Exactly 128 bytes: accepted.
    comp.send(id, ClientMessage::SetTitle { title: "b".repeat(MAX_TITLE_BYTES) });
    comp.pump();
    client.sync(&mut comp);
    assert!(client.events().is_empty());
    assert_eq!(comp.window(id).unwrap().title.len(), MAX_TITLE_BYTES);

    // Stored titles are sanitized, not raw.
    comp.send(id, ClientMessage::SetTitle { title: "x\u{202E}y".to_string() });
    comp.pump();
    assert_eq!(comp.window(id).unwrap().title, "xy");
}

#[test]
fn toolkit_set_title_truncates_at_a_char_boundary() {
    // 70 "ä" = 140 UTF-8 bytes; truncation must land on a boundary.
    let long = "ä".repeat(70);
    let short = toolkit_set_title(&long);
    assert_eq!(short.len(), MAX_TITLE_BYTES);
    assert_eq!(short.chars().count(), MAX_TITLE_BYTES / 2);
    // Short titles pass through sanitized and unchanged in length.
    assert_eq!(toolkit_set_title("he\u{200D}llo"), "he\u{200D}llo");
}