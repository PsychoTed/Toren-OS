// SPDX-License-Identifier: MIT OR Apache-2.0
//! Feature-only probe. No file picker or import command.
use libtoren::{Deadline, Endpoint, clock_get, startup::Startup};
use theme_reader::{ImportFailed, Rejection};
use toren_settings::{Client, Key, Theme, ThemeId, ThemeOp, ThemeResult, Value};

pub fn run(start: &Startup<'_>) {
    let launcher = start.capability("launcher").unwrap();
    let spawner = start.capability("spawner").unwrap();
    let settings = Client(Endpoint(start.capability("settings").unwrap()));
    let current = || {
        settings
            .get(
                Key::Theme,
                Deadline::At(clock_get().unwrap() + 1_000_000_000),
            )
            .unwrap()
    };
    let before = current();
    let read = |id: &str, bytes: &[u8]| {
        // SAFETY: single-threaded startup, the shell maps nothing at this window offset.
        unsafe { theme_reader::read(launcher, spawner, ThemeId::new(id).unwrap(), bytes) }
    };
    assert_eq!(
        read("fault", b"[theme]\nid=\"fault\"\nbase=\"day\""),
        Err(ImportFailed::Child(libtoren::ExitStatus::Exited(
            libtoren::PANIC_EXIT_CODE
        )))
    );
    assert_eq!(current(), before);
    assert_eq!(
        read("stall", b"[theme]\nid=\"stall\"\nbase=\"day\""),
        Err(ImportFailed::Timeout)
    );
    assert_eq!(current(), before);
    for (input, reason) in [
        ("[theme", Rejection::Syntax),
        (
            "[theme]\nid=\"bad\"\nbase=\"day\"\n[colors]\ntext=\"#FFFFFF\"",
            Rejection::Contrast,
        ),
        (
            "[theme]\nid=\"bad\"\nbase=\"night\"\n[colors]\naccent=\"#56C8E8\"",
            Rejection::ReservedColour,
        ),
        (
            "[theme]\nid=\"bad\"\nbase=\"day\"\n[shape]\npanel_height=9223372036854775808",
            Rejection::IntegerOverflow,
        ),
        (
            concat!(
                "[theme]\nname=\"",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdefX\""
            ),
            Rejection::StringTooLong,
        ),
    ] {
        assert_eq!(
            read("bad", input.as_bytes()),
            Err(ImportFailed::Rejected(reason))
        );
    }
    assert_eq!(
        read("forged", b"[theme]\nid=\"forged\"\nbase=\"night\""),
        Err(ImportFailed::Invalid)
    );
    static MAX: [u8; theme_reader::MAX_BYTES + 1] = {
        let mut bytes = [b' '; theme_reader::MAX_BYTES + 1];
        let head = b"[theme]\nid=\"max\"\nbase=\"night\"\n";
        let mut i = 0;
        while i < head.len() {
            bytes[i] = head[i];
            i += 1;
        }
        bytes
    };
    assert_eq!(
        read("max", &MAX),
        Err(ImportFailed::Rejected(Rejection::FileTooLarge))
    );
    assert!(read("max", &MAX[..theme_reader::MAX_BYTES]).is_ok());
    let v = read(
        "ok",
        b"[theme]\nid=\"ok\"\nbase=\"day\"\n[shape]\npanel_height=123",
    )
    .unwrap();
    assert_eq!(v.panel_height, Some(64));
    assert!(v.settings().any(|value| value == Value::Theme(Theme::Day)));
    assert_eq!(current(), before);
    let deadline = || Deadline::At(clock_get().unwrap() + 9_000_000_000);
    let id = ThemeId::new("ok").unwrap();
    assert_eq!(
        settings.import_theme(id, &v, deadline()).unwrap().result,
        ThemeResult::Ok
    );
    assert_eq!(current(), before);
    let other = read("ok", b"[theme]\nid=\"ok\"\nbase=\"night\"").unwrap();
    assert_eq!(
        settings
            .import_theme(id, &other, deadline())
            .unwrap()
            .result,
        ThemeResult::Exists
    );
    let report = settings.theme_file(ThemeOp::Check, id, deadline()).unwrap();
    assert_eq!(report.result, ThemeResult::Ok);
    // Only the first candidate has a reserved panel height.
    assert_eq!(report.unused, 1);
    assert_eq!(current(), before);
    let _ = libtoren::debug_write("theme-reader: isolation checks passed\n");
}
