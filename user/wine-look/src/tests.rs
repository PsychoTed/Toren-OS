// SPDX-License-Identifier: MIT OR Apache-2.0

use super::*;
use alloc::string::ToString;
use proptest::prelude::*;
use toren_settings::NIGHT;

const FONT: &str = "Noto Sans";
/// As Wine 11 writes it.
const FILE: &str = "WINE REGISTRY Version 2
;; All keys relative to REGISTRY\\\\User\\\\S-1-5-21-0-0-0-1000

#arch=win64

[Control Panel\\\\Colors] 1798390823
#time=1dd9623c352903e
\"ActiveBorder\"=\"255 255 255\"
\"Extra\"=\"1 2 3\"
\"window\"=\"255 255 255\"

[Control Panel\\\\Desktop\\\\WindowMetrics] 1798390823
#time=1dd9623c352abd2
\"CaptionFont\"=hex:0a,00,00,00,\\
  00,00,\\
  00,00
\"CaptionWidth\"=\"18\"

[Software\\\\a \\\"]b\\\\Control Panel\\\\Colors] 1798390823
@=\"[Control Panel\\\\\\\\Colors]\"
\"Window\"=\"10 20 30\"
";

fn look(registry: &str) -> String {
    apply(registry, &NIGHT, FONT).unwrap()
}

#[test]
fn values_are_replaced_and_the_rest_stays() {
    let text = look(FILE);
    let colours = r"Control Panel\\Colors";
    assert_eq!(value(&text, colours, "\"Window\""), Some("\"16 20 28\""));
    assert_eq!(value(&text, colours, "\"Extra\""), Some("\"1 2 3\""));
    let metrics = r"Control Panel\\Desktop\\WindowMetrics";
    let caption = value(&text, metrics, "\"CaptionFont\"").unwrap();
    assert!(caption.starts_with("hex:ff,ff,ff,ff,00,"), "{caption}");
    assert_eq!(value(&text, metrics, "\"CaptionWidth\""), Some("\"18\""));
    // Nothing is left of the longer value, and none is there twice.
    assert!(!text.contains("00,00,\\") && !text.contains("\"window\""));
    let other = "[Software\\\\a \\\"]b\\\\Control Panel\\\\Colors] 1798390823\n@=\"[Control Panel\\\\\\\\Colors]\"\n\"Window\"=\"10 20 30\"\n";
    assert!(text.contains(other));
    for section in [colours, metrics, r"Software\\Wine\\Fonts\\Replacements"] {
        assert_eq!(
            text.matches(&format!("\n[{section}]")).count(),
            1,
            "{section}"
        );
    }
}

#[test]
fn it_is_written_once_for_each_look() {
    let text = look(FILE);
    assert_eq!(apply(&text, &NIGHT, FONT), None);
    // The user's own choice stays, until Toren looks different.
    let own = text.replace("\"Window\"=\"16 20 28\"", "\"Window\"=\"0 0 0\"");
    assert_ne!(own, text);
    assert_eq!(apply(&own, &NIGHT, FONT), None);
    let mut palette = NIGHT;
    palette.background = [1, 2, 3];
    let text = apply(&own, &palette, FONT).unwrap();
    assert_eq!(
        value(&text, r"Control Panel\\Colors", "\"Window\""),
        Some("\"1 2 3\"")
    );
    assert!(apply(&text, &palette, "Other").is_some());
}

#[test]
fn a_programs_first_setting_is_written_once_and_never_over_the_users() {
    let (key, name, first) = FIRST_SETTINGS[0];
    let text = look(FILE);
    assert_eq!(value(&text, key, name), Some(first));
    // Steam has the box ticked again, and later Toren looks different.
    let line = format!("{name}={first}");
    let own = text.replace(&line, &format!("{name}=dword:00000001"));
    let own = with(&own, NOTE, &[("\"Look\"".to_owned(), "\"old\"".to_owned())]);
    let newer = look(&own);
    assert_eq!(value(&newer, key, name), Some("dword:00000001"));
    // A `C:` from before this, with Steam in it.
    let old = format!("{FILE}\n[{key}] 1798390823\n#time=1\n\"Language\"=\"english\"\n");
    let old = look(&old);
    assert_eq!(value(&old, key, name), Some(first));
    assert_eq!(value(&old, key, "\"Language\""), Some("\"english\""));
    assert_eq!(old.matches(&format!("\n[{key}]")).count(), 1);
}

#[test]
fn without_a_file_there_is_a_new_one() {
    let text = look("");
    assert!(text.starts_with("WINE REGISTRY Version 2\n\n"));
    assert_eq!(apply(&text, &NIGHT, FONT), None);
}

#[test]
fn what_is_not_known_is_left_alone() {
    for registry in ["WINE REGISTRY Version 3\n", "REGEDIT4\n", "\n"] {
        assert_eq!(apply(registry, &NIGHT, FONT), None);
    }
    for font in [
        "",
        "a\"b",
        "a\\b",
        "a\nb",
        "a name of more than 31 characters",
    ] {
        assert_eq!(apply(FILE, &NIGHT, font), None);
    }
}

#[test]
fn a_font_is_92_bytes() {
    let font = log_font(13, FONT);
    let bytes: Vec<u8> = font
        .strip_prefix("hex:")
        .unwrap()
        .split(',')
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect();
    assert_eq!(bytes.len(), 92);
    assert_eq!(&bytes[..4], (-13i32).to_le_bytes());
    assert_eq!(&bytes[28..32], [b'N', 0, b'o', 0]);
    assert_eq!(&bytes[90..], [0, 0]);
}

proptest! {
    /// Whatever the file has: it does not panic, a second time changes nothing, and lines of other sections stay.
    #[test]
    fn any_file(lines in prop::collection::vec(prop_oneof![
        Just("[Control Panel\\\\Colors] 1".to_string()),
        Just("[Other]".to_string()),
        Just("\"Window\"=hex:00,\\".to_string()),
        Just("  00".to_string()),
        Just("\"Window\"=\"1\"".to_string()),
        "[\\PC]{0,12}",
    ], 0..20)) {
        let registry = format!("{HEADER}\n{}", lines.join("\n"));
        let text = look(&registry);
        prop_assert_eq!(apply(&text, &NIGHT, FONT), None);
        prop_assert_eq!(value(&text, r"Control Panel\\Colors", "\"Window\"").is_some(), true);
    }
}
