// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui::{
    CloseDecision, Event, MAX_TITLE_BYTES, Size, WindowControl, WindowTitle, headless::Headless,
};

#[test]
fn title_limit_is_bytes_and_never_splits_a_scalar() {
    let mut surface = Headless::new(Size {
        width: 1,
        height: 1,
    })
    .unwrap();
    let prefix = "x".repeat(MAX_TITLE_BYTES - 2);
    let title = format!("{prefix}💻!");
    assert_eq!(WindowTitle::new(&title).as_str(), prefix);
    surface.set_title(&title).unwrap();
    assert_eq!(surface.title(), prefix);
    let title = format!("{prefix}é!");
    surface.set_title(&title).unwrap();
    assert_eq!(surface.title().len(), MAX_TITLE_BYTES);
    assert!(surface.title().ends_with('é'));
}

#[test]
fn close_answers_respect_serials_across_reconnect() {
    let mut surface = Headless::new(Size {
        width: 1,
        height: 1,
    })
    .unwrap();
    let Event::CloseRequested { serial } = surface.request_close().unwrap() else {
        panic!()
    };
    assert_eq!(
        surface.answer_close(serial, CloseDecision::Pending),
        Ok(None)
    );
    assert_eq!(
        surface.request_close(),
        Ok(Event::CloseRequested { serial })
    );
    assert_eq!(
        surface.answer_close(serial, CloseDecision::KeepOpen),
        Ok(None)
    );
    assert_eq!(surface.answer_close(serial, CloseDecision::Close), Ok(None));
    surface.disconnect().unwrap();
    surface.reconnect().unwrap();
    let Event::CloseRequested { serial: fresh } = surface.request_close().unwrap() else {
        panic!()
    };
    assert_ne!(serial, fresh);
    assert_eq!(surface.answer_close(serial, CloseDecision::Close), Ok(None));
    assert_eq!(
        surface.answer_close(fresh, CloseDecision::Close),
        Ok(Some(Event::SurfaceClosed))
    );
    assert!(surface.draw_next().is_none());
}
